//! Výběr souborů systémovým dialogem přes xdg-desktop-portal (`org.freedesktop.portal.FileChooser`).
//!
//! Portál je standardní rozhraní Freedesktop: dialog vykreslí prostředí (GTK, KDE, XApp…),
//! takže vypadá jako ostatní aplikace a funguje i ve Flatpaku. Postup podle specifikace:
//! přihlásit se k signálu `Response` objektu požadavku (`…/request/<odesílatel>/<token>`),
//! pak zavolat `OpenFile` se stejným `handle_token` a počkat na odpověď.

use std::collections::HashMap;
use std::path::PathBuf;

use futures_util::StreamExt;
use zbus::zvariant::{OwnedValue, Value};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const OBJECT: &str = "/org/freedesktop/portal/desktop";

/// Otevře dialog pro výběr jednoho nebo více souborů. Prázdný seznam = zrušeno.
pub async fn pick_files(title: &str) -> Result<Vec<PathBuf>, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("D-Bus relace: {e}"))?;
    let token = format!("tymy{}", uuid_like());
    let sender = conn
        .unique_name()
        .ok_or("D-Bus bez jména odesílatele")?
        .trim_start_matches(':')
        .replace('.', "_");
    let request_path = format!("{OBJECT}/request/{sender}/{token}");
    let request = zbus::Proxy::new(
        &conn,
        DESTINATION,
        request_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await
    .map_err(|e| format!("portál: {e}"))?;
    // nejdřív odběr odpovědi, až pak volání (jinak by mohla odpověď proletět)
    let mut responses = request
        .receive_signal("Response")
        .await
        .map_err(|e| format!("portál: {e}"))?;
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("multiple", Value::from(true));
    options.insert("modal", Value::from(true));
    conn.call_method(
        Some(DESTINATION),
        OBJECT,
        Some("org.freedesktop.portal.FileChooser"),
        "OpenFile",
        &("", title, options),
    )
    .await
    .map_err(|e| format!("dialog výběru souborů není dostupný: {e}"))?;
    let msg = responses.next().await.ok_or("portál neodpověděl")?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg
        .body()
        .deserialize()
        .map_err(|e| format!("odpověď portálu: {e}"))?;
    // 0 = vybráno, 1 = zrušeno uživatelem, 2 = jiná chyba
    if code != 0 {
        return Ok(vec![]);
    }
    let uris: Vec<String> = results
        .get("uris")
        .and_then(|v| Vec::<String>::try_from(v.clone()).ok())
        .unwrap_or_default();
    Ok(uris.iter().filter_map(|u| path_from_uri(u)).collect())
}

/// Náhodný kus tokenu požadavku (stačí jedinečnost v rámci relace).
fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{:x}{:x}", n, std::process::id())
}

/// `file:///cesta%20s%20mezerou` → cesta. Jiná schémata (portál je nevrací) se ignorují.
pub fn path_from_uri(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%' && i + 2 < bytes.len())
            .then(|| Some(hex(bytes[i + 1])? * 16 + hex(bytes[i + 2])?))
            .flatten();
        match escaped {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris() {
        assert_eq!(
            path_from_uri("file:///home/a/Sta%C5%BEen%C3%A9/x%20y.pdf"),
            Some(PathBuf::from("/home/a/Stažené/x y.pdf"))
        );
        assert_eq!(path_from_uri("/home/a/x"), None);
        assert_eq!(path_from_uri("file:///a%2"), Some(PathBuf::from("/a%2")));
    }
}
