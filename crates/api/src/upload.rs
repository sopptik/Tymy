//! Odeslání souboru do chatu (pracovní účet), stejně jako oficiální klient:
//!
//! 1. nahrát soubor do OneDrive odesílatele, do složky chatových souborů
//!    (anglicky „Microsoft Teams Chat Files“, v češtině „Soubory z chatu aplikace
//!    Microsoft Teams“; název je lokalizovaný, hledáme ho mezi známými názvy),
//! 2. vytvořit sdílecí odkaz jen pro členy chatu (`createLink`, `scope: users`),
//! 3. poslat zprávu s přílohou v `properties.files`.
//!
//! Tvar `properties.files` podle přijatých zpráv se soubory z OneDrive (ověřeno na vlastní
//! historii 2026-12-07): `id == itemid` (listItemUniqueId), `objectUrl == fileInfo.fileUrl`
//! (webUrl souboru), `baseUrl == fileInfo.siteUrl` (adresa OneDrive s lomítkem na konci),
//! `fileInfo.shareUrl` = sdílecí odkaz, `state: active`, `fileChicletState.serviceName:
//! teams`. Nahrání a sdílení jde přes Graph (token má `Files.ReadWrite.All`). OneDrive se
//! používá **jen** k tomuto (souhlas uživatele 2026-11-09).

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tymy_core::{Error, Result};
use url::Url;

use crate::http::{Http, SendLogged, check, json as read_json, net_err};

/// Známé názvy složky chatových souborů v OneDrive (podle jazyka OneDrive).
/// Ověřeno: čeština (vlastní historie 2026-12-07); angličtina podle dokumentace Microsoftu.
pub const CHAT_FOLDER_NAMES: &[&str] = &[
    "Microsoft Teams Chat Files",
    "Soubory z chatu aplikace Microsoft Teams",
];

/// Do této velikosti se soubor nahraje jedním `PUT …/content`, větší přes upload session.
const SIMPLE_MAX: u64 = 4 * 1024 * 1024;
/// Velikost části při nahrávání přes session (násobek 320 KiB, jak Graph vyžaduje).
const CHUNK: u64 = 16 * 320 * 1024;
/// Na nahrání velké části nestačí výchozí timeout klienta.
const CHUNK_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Id složky chatových souborů z výpisu `GET /v1.0/me/drive/root/children`.
pub fn find_chat_folder(children: &Value) -> Option<String> {
    children["value"].as_array()?.iter().find_map(|item| {
        let name = item["name"].as_str()?;
        (item.get("folder").is_some() && CHAT_FOLDER_NAMES.contains(&name))
            .then(|| item["id"].as_str().map(str::to_owned))
            .flatten()
    })
}

/// Název souboru jako segment cesty Graph (`…/items/{id}:/{název}:/…`).
fn encode_segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Cesta Graph k souboru `name` ve složce `folder_id`, s příponou (`/content`, …).
pub fn item_path(folder_id: &str, name: &str, suffix: &str) -> String {
    format!(
        "/v1.0/me/drive/items/{}:/{}:{suffix}",
        encode_segment(folder_id),
        encode_segment(name)
    )
}

/// Tělo `createLink`: odkaz jen pro čtení, jen pro dané lidi (object id).
pub fn link_request(recipients: &[String]) -> Value {
    json!({
        "type": "view",
        "scope": "users",
        "recipients": recipients.iter().map(|id| json!({"objectId": id})).collect::<Vec<_>>(),
    })
}

/// Položka `properties.files` pro nahraný soubor.
/// `item` = driveItem (`id`, `name`, `webUrl`, `sharepointIds`), `link` = odpověď
/// `createLink` (`id`, `link.webUrl`).
pub fn file_property(item: &Value, link: &Value) -> Result<Value> {
    let missing = |what: &str| Error::Protocol(format!("odpověď OneDrive bez {what}"));
    let name = item["name"].as_str().ok_or_else(|| missing("name"))?;
    let web_url = item["webUrl"].as_str().ok_or_else(|| missing("webUrl"))?;
    let ids = &item["sharepointIds"];
    let unique = ids["listItemUniqueId"]
        .as_str()
        .ok_or_else(|| missing("sharepointIds.listItemUniqueId"))?;
    let mut site = ids["siteUrl"]
        .as_str()
        .ok_or_else(|| missing("sharepointIds.siteUrl"))?
        .to_owned();
    if !site.ends_with('/') {
        site.push('/');
    }
    let share_url = link["link"]["webUrl"]
        .as_str()
        .ok_or_else(|| missing("link.webUrl"))?;
    let ext = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    Ok(json!({
        "@type": "http://schema.skype.com/File",
        "version": 2,
        "id": unique,
        "itemid": unique,
        "baseUrl": site,
        "objectUrl": web_url,
        "type": ext,
        "title": name,
        "fileName": name,
        "fileType": ext,
        "state": "active",
        "providerData": "",
        "botFileProperties": {},
        "permissionScope": "users",
        "fileInfo": {
            "itemId": null,
            "fileUrl": web_url,
            "siteUrl": site,
            "serverRelativeUrl": "",
            "shareUrl": share_url,
            "shareId": link["id"].as_str(),
        },
        "fileChicletState": {"serviceName": "teams", "state": "active"},
        "filePreview": {"previewUrl": "", "previewHeight": 0, "previewWidth": 0},
    }))
}

/// Adresa upload session: jen https na SharePoint / OneDrive (token se na ni neposílá).
fn upload_target(url: &str) -> Result<Url> {
    let u = Url::parse(url).map_err(|e| Error::Protocol(format!("uploadUrl: {e}")))?;
    let ok = u.scheme() == "https"
        && u.host_str().is_some_and(|h| {
            h.ends_with(".sharepoint.com")
                || h.ends_with(".sharepoint.de")
                || h.ends_with(".svc.ms")
        });
    if !ok && !(cfg!(test) && u.host_str() == Some("127.0.0.1")) {
        return Err(Error::Protocol(format!(
            "upload mimo SharePoint: {}",
            u.host_str().unwrap_or("?")
        )));
    }
    Ok(u)
}

/// Nahraje soubor `path` jako `name` do složky `folder_id`; vrátí driveItem.
/// Při shodě jmen OneDrive soubor přejmenuje (`conflictBehavior: rename`).
/// `progress` dostává počet už nahraných bajtů tohoto souboru (po každé části).
pub async fn upload(
    http: &Http,
    graph_base: &str,
    token: &str,
    folder_id: &str,
    name: &str,
    path: &Path,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> Result<Value> {
    let io = |e: std::io::Error| Error::Other(format!("čtení {}: {e}", path.display()));
    let size = tokio::fs::metadata(path).await.map_err(io)?.len();
    if size <= SIMPLE_MAX {
        let bytes = tokio::fs::read(path).await.map_err(io)?;
        let url = format!(
            "{graph_base}{}?@microsoft.graph.conflictBehavior=rename",
            item_path(folder_id, name, "/content")
        );
        let resp = http
            .client
            .put(url)
            .bearer_auth(token)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes)
            .timeout(CHUNK_TIMEOUT)
            .send_logged()
            .await
            .map_err(net_err)?;
        let item = read_json(check(resp).await?).await?;
        progress(size);
        return Ok(item);
    }
    // větší soubor: upload session a části
    let resp = http
        .client
        .post(format!(
            "{graph_base}{}",
            item_path(folder_id, name, "/createUploadSession")
        ))
        .bearer_auth(token)
        .json(&json!({"item": {"@microsoft.graph.conflictBehavior": "rename"}}))
        .send_logged()
        .await
        .map_err(net_err)?;
    let session: Value = read_json(check(resp).await?).await?;
    let target = upload_target(
        session["uploadUrl"]
            .as_str()
            .ok_or_else(|| Error::Protocol("createUploadSession bez uploadUrl".into()))?,
    )?;
    let mut file = tokio::fs::File::open(path).await.map_err(io)?;
    let mut start = 0u64;
    loop {
        let len = CHUNK.min(size - start);
        let mut buf = vec![0u8; len as usize];
        file.read_exact(&mut buf).await.map_err(io)?;
        let end = start + len - 1;
        let resp = http
            .client
            .put(target.clone())
            .header(
                reqwest::header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{size}"),
            )
            .body(buf)
            .timeout(CHUNK_TIMEOUT)
            .send_logged()
            .await
            .map_err(net_err)?;
        let resp = check(resp).await?;
        start = end + 1;
        progress(start);
        if start >= size {
            // poslední část: odpověď je driveItem
            return read_json(resp).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    #[test]
    fn finds_localized_chat_folder() {
        let children = json!({"value": [
            {"id": "1", "name": "Dokumenty", "folder": {}},
            {"id": "2", "name": "Soubory z chatu aplikace Microsoft Teams", "folder": {}},
            {"id": "3", "name": "Microsoft Teams Chat Files"}
        ]});
        assert_eq!(find_chat_folder(&children).as_deref(), Some("2"));
        assert_eq!(find_chat_folder(&json!({"value": []})), None);
    }

    #[test]
    fn encodes_item_path() {
        assert_eq!(
            item_path("01AB!C", "zpráva 1#.pdf", "/content"),
            "/v1.0/me/drive/items/01AB%21C:/zpr%C3%A1va%201%23.pdf:/content"
        );
    }

    #[test]
    fn builds_file_property() {
        // smyšlená data
        let item = json!({
            "id": "01X", "name": "Zpráva.PDF",
            "webUrl": "https://contoso-my.sharepoint.com/personal/jana/Documents/Soubory%20z%20chatu/Zpr%C3%A1va.PDF",
            "sharepointIds": {"listItemUniqueId": "aaaa-bbbb", "siteUrl": "https://contoso-my.sharepoint.com/personal/jana"}
        });
        let link = json!({"id": "perm-1", "link": {"webUrl": "https://contoso-my.sharepoint.com/:b:/g/personal/jana/xyz"}});
        let p = file_property(&item, &link).unwrap();
        assert_eq!(p["id"], "aaaa-bbbb");
        assert_eq!(p["itemid"], p["id"]);
        assert_eq!(p["objectUrl"], p["fileInfo"]["fileUrl"]);
        assert_eq!(
            p["baseUrl"],
            "https://contoso-my.sharepoint.com/personal/jana/"
        );
        assert_eq!(p["fileInfo"]["siteUrl"], p["baseUrl"]);
        assert_eq!(p["fileType"], "pdf");
        assert_eq!(p["fileName"], "Zpráva.PDF");
        assert_eq!(
            p["fileInfo"]["shareUrl"],
            "https://contoso-my.sharepoint.com/:b:/g/personal/jana/xyz"
        );
        assert_eq!(p["permissionScope"], "users");
        assert!(file_property(&json!({"name": "x"}), &link).is_err());
    }

    #[test]
    fn link_only_for_chat_members() {
        let r = link_request(&["oid-1".into(), "oid-2".into()]);
        assert_eq!(r["scope"], "users");
        assert_eq!(r["type"], "view");
        assert_eq!(r["recipients"][1]["objectId"], "oid-2");
    }

    fn temp_file(name: &str, len: usize) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tymy-upload-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, vec![7u8; len]).unwrap();
        p
    }

    #[tokio::test]
    async fn small_file_is_put_with_token() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/v1.0/me/drive/items/F1:/a.txt:/content"))
            .and(query_param("@microsoft.graph.conflictBehavior", "rename"))
            .and(header("Authorization", "Bearer t"))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(json!({"id": "I1", "name": "a.txt"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let p = temp_file("a.txt", 10);
        let seen = std::sync::Mutex::new(vec![]);
        let item = upload(
            &Http::new().unwrap(),
            &server.uri(),
            "t",
            "F1",
            "a.txt",
            &p,
            &|n| seen.lock().unwrap().push(n),
        )
        .await
        .unwrap();
        assert_eq!(item["id"], "I1");
        assert_eq!(*seen.lock().unwrap(), vec![10]);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn large_file_goes_in_chunks_without_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(
                "/v1.0/me/drive/items/F1:/big.bin:/createUploadSession",
            ))
            .and(header("Authorization", "Bearer t"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"uploadUrl": format!("{}/up/session", server.uri())})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let size = (CHUNK + 5) as usize;
        Mock::given(method("PUT"))
            .and(path("/up/session"))
            .respond_with(move |req: &Request| {
                assert!(
                    req.headers.get("authorization").is_none(),
                    "token mimo Graph"
                );
                let range = req.headers.get("content-range").unwrap().to_str().unwrap();
                if range.ends_with(&format!("-{}/{size}", size - 1)) {
                    ResponseTemplate::new(201).set_body_json(json!({"id": "I2"}))
                } else {
                    assert_eq!(range, format!("bytes 0-{}/{size}", CHUNK - 1));
                    ResponseTemplate::new(202).set_body_json(json!({"nextExpectedRanges": []}))
                }
            })
            .expect(2)
            .mount(&server)
            .await;
        let p = temp_file("big.bin", size);
        let seen = std::sync::Mutex::new(vec![]);
        let item = upload(
            &Http::new().unwrap(),
            &server.uri(),
            "t",
            "F1",
            "big.bin",
            &p,
            &|n| seen.lock().unwrap().push(n),
        )
        .await
        .unwrap();
        assert_eq!(item["id"], "I2");
        // průběh po každé části
        assert_eq!(*seen.lock().unwrap(), vec![CHUNK, size as u64]);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
