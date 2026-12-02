//! Přihlášení přes systémový **microsoft-identity-broker** (D-Bus).
//!
//! Organizace s podmíněným přístupem často vyžadují *registrované / spravované zařízení*
//! (chyba `AADSTS53003`, stav zařízení „Unregistered“). Na Linuxu k tomu Microsoft dodává
//! službu `microsoft-identity-broker` (balíček z packages.microsoft.com, tahá si ho i
//! Edge / `intune-portal`). Broker provede workplace-join, drží PRT zařízení a vydává
//! tokeny, které politiku splní. Tohle je oficiální cesta, ne obcházení kontroly:
//! zařízení se u Entra ID řádně zaregistruje.
//!
//! Komunikace je přes D-Bus relaci:
//! - služba `com.microsoft.identity.broker1`,
//! - objekt `/com/microsoft/identity/broker1`,
//! - rozhraní `com.microsoft.identity.Broker1`.
//!
//! Metody `acquireTokenInteractively`, `acquireTokenSilently`, `getAccounts` berou tři
//! řetězce (`protocol_version` = „0.0“, `correlation_id` = UUID, `request` = JSON) a vrací
//! JSON řetězec. Tvar JSON vychází z veřejné reimplementace brokeru (projekt Himmelblau)
//! a z MSAL; **NEOVĚŘENO** proti skutečnému microsoft-identity-broker — doladí se odchytem
//! (`dbus-monitor`) z Edge / intune-portal, viz `tymy-cli broker`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tymy_core::{Error, Result};

use super::token::TokenSet;
use crate::endpoints::Endpoints;

const SERVICE: &str = "com.microsoft.identity.broker1";
const OBJECT: &str = "/com/microsoft/identity/broker1";
const INTERFACE: &str = "com.microsoft.identity.Broker1";
const PROTOCOL_VERSION: &str = "0.0";
/// `authorizationType` tichého získání tokenu (viz [`AuthParameters`]).
const SILENT_AUTHORIZATION_TYPE: u32 = 1;

/// Návratová adresa brokeru (MSAL ji u desktopových klientů používá takto). NEOVĚŘENO.
const BROKER_REDIRECT: &str = "https://login.microsoftonline.com/common/oauth2/nativeclient";

/// Účet, jak ho vrací `getAccounts` (předává se zpět do tichého získání tokenu).
/// Pole si nevykládáme, jen je vracíme beze změny; proto je držíme jako `Value`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BrokerAccount(pub Value);

impl BrokerAccount {
    /// `username` (UPN) účtu, pokud ho broker uvedl.
    pub fn username(&self) -> Option<&str> {
        self.0.get("username").and_then(Value::as_str)
    }

    pub fn home_account_id(&self) -> Option<&str> {
        self.0.get("homeAccountId").and_then(Value::as_str)
    }
}

/// Předpona uloženého přihlášení účtu přes broker (v klíčence místo refresh tokenu).
const CREDENTIAL_PREFIX: &str = "broker:";

/// Hodnota do klíčenky pro účet přihlášený přes broker: účet od brokeru (žádné tajemství,
/// token drží broker), podle něj se pak tokeny získávají tiše.
pub fn credential(account: &BrokerAccount) -> String {
    format!("{CREDENTIAL_PREFIX}{}", account.0)
}

/// Je uložené přihlášení účtem brokeru? Pak vrátí účet.
pub fn parse_credential(stored: &str) -> Option<BrokerAccount> {
    let json = stored.strip_prefix(CREDENTIAL_PREFIX)?;
    serde_json::from_str(json).ok().map(BrokerAccount)
}

/// Parametry požadavku na broker (zabalují se do `{"authParameters": …}`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthParameters<'a> {
    authority: String,
    client_id: &'a str,
    redirect_uri: &'a str,
    requested_scopes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<&'a str>,
    /// Druh tichého získání; broker bez něj odpoví „GetTokenSilently called with invalid
    /// type: 0“. Přijme 1, 3 a 4 (2, 5–10 odmítne), ověřeno naživo 2026-12-02.
    #[serde(skip_serializing_if = "Option::is_none")]
    authorization_type: Option<u32>,
    additional_query_parameters_for_authorization: Value,
}

#[derive(Serialize)]
struct TokenRequest<'a> {
    #[serde(rename = "authParameters")]
    auth_parameters: AuthParameters<'a>,
}

/// Úspěšná odpověď brokeru s tokenem.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrokerTokenResponse {
    access_token: String,
    #[serde(default)]
    id_token: Option<String>,
    /// Vypršení: epocha v sekundách (někdy v ms); rozlišíme podle velikosti.
    #[serde(default)]
    expires_on: Option<i64>,
    #[serde(default)]
    account: Option<Value>,
}

impl BrokerTokenResponse {
    fn into_token_set(self) -> TokenSet {
        use chrono::{Duration, Utc};
        let expires_at = match self.expires_on {
            // > rok 2001 v ms → je to v milisekundách
            Some(e) if e > 100_000_000_000 => {
                chrono::DateTime::from_timestamp_millis(e).unwrap_or_else(Utc::now)
            }
            Some(e) => chrono::DateTime::from_timestamp(e, 0).unwrap_or_else(Utc::now),
            None => Utc::now() + Duration::hours(1),
        };
        TokenSet {
            access_token: self.access_token,
            // Broker drží PRT a obnovuje si token sám (tichým voláním), ne refresh tokenem.
            refresh_token: None,
            id_token: self.id_token,
            expires_at,
        }
    }
}

/// Výsledek získání tokenu i s účtem (pro pozdější tiché obnovení přes broker).
/// `Debug` tokeny rediguje (viz [`TokenSet`]).
#[derive(Debug)]
pub struct BrokerToken {
    pub tokens: TokenSet,
    pub account: Option<BrokerAccount>,
}

fn to_json(v: &impl Serialize) -> Result<String> {
    serde_json::to_string(v).map_err(|e| Error::Protocol(format!("požadavek na broker: {e}")))
}

/// Autorita pro broker: konkrétní tenant, jinak `organizations`.
fn authority(ep: &Endpoints) -> String {
    ep.authority.clone()
}

/// Rozebere odpověď brokeru: buď token, nebo chybová zpráva brokeru.
fn parse_token_response(json: &str) -> Result<BrokerToken> {
    let v: Value = serde_json::from_str(json)
        .map_err(|e| Error::Protocol(format!("odpověď brokeru není JSON: {e}")))?;
    if let Some(tok) = v.get("brokerTokenResponse") {
        if tok.get("accessToken").is_none() {
            // chyba bývá i uvnitř brokerTokenResponse
            return Err(Error::Auth(broker_error(tok)));
        }
        let resp: BrokerTokenResponse = serde_json::from_value(tok.clone())
            .map_err(|e| Error::Protocol(format!("brokerTokenResponse: {e}")))?;
        let account = resp.account.clone().map(BrokerAccount);
        return Ok(BrokerToken {
            tokens: resp.into_token_set(),
            account,
        });
    }
    Err(Error::Auth(broker_error(&v)))
}

/// Čitelná chybová hláška z odpovědi brokeru (tvarů je víc, zkoušíme známé).
fn broker_error(v: &Value) -> String {
    let s = |k: &str| v.get(k).and_then(Value::as_str);
    if let Some(err) = v.get("error") {
        let code = err.get("code").and_then(Value::as_i64);
        let ctx = err
            .get("context")
            .and_then(Value::as_str)
            .or_else(|| err.get("status").and_then(Value::as_str));
        return match (code, ctx) {
            (Some(c), Some(ctx)) => format!("broker: chyba {c} ({ctx})"),
            (_, Some(ctx)) => format!("broker: {ctx}"),
            _ => format!("broker: {err}"),
        };
    }
    if let Some(desc) = s("errorDescription").or_else(|| s("error_description")) {
        return format!("broker: {desc}");
    }
    // tělo může obsahovat tokeny: vypsat jen klíče a krátké hodnoty
    let keys: Vec<String> = match v {
        Value::Object(m) => m
            .iter()
            .map(|(k, val)| match val {
                Value::String(t) if t.len() <= 80 => format!("{k}={t}"),
                Value::Number(n) => format!("{k}={n}"),
                Value::Bool(b) => format!("{k}={b}"),
                _ => k.clone(),
            })
            .collect(),
        _ => vec![],
    };
    format!("broker vrátil neznámou odpověď: {}", keys.join(", "))
}

/// Klient systémového brokeru přes D-Bus relaci.
pub struct Broker {
    conn: zbus::Connection,
}

impl Broker {
    /// Připojí se k D-Bus relaci. `None`, když relace není dostupná.
    pub async fn connect() -> Result<Self> {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| Error::Auth(format!("D-Bus relace není dostupná: {e}")))?;
        Ok(Self { conn })
    }

    /// Je broker v relaci dostupný? Stačí, že běží, nebo ho D-Bus umí spustit
    /// (služba je „activatable“, spustí se až prvním voláním). Nevolá žádnou jeho metodu.
    pub async fn available(&self) -> bool {
        let Ok(proxy) = zbus::fdo::DBusProxy::new(&self.conn).await else {
            return false;
        };
        let name: zbus::names::BusName<'_> = SERVICE.try_into().expect("platné sběrnicové jméno");
        if proxy.name_has_owner(name).await.unwrap_or(false) {
            return true;
        }
        proxy
            .list_activatable_names()
            .await
            .is_ok_and(|names| names.iter().any(|n| n.as_str() == SERVICE))
    }

    /// Zavolá metodu brokeru; vrátí JSON řetězec odpovědi.
    async fn call(&self, method: &str, request: &str) -> Result<String> {
        let correlation = uuid::Uuid::new_v4().to_string();
        let reply = self
            .conn
            .call_method(
                Some(SERVICE),
                OBJECT,
                Some(INTERFACE),
                method,
                &(PROTOCOL_VERSION, correlation.as_str(), request),
            )
            .await
            .map_err(|e| Error::Auth(format!("broker {method}: {e}")))?;
        reply
            .body()
            .deserialize::<String>()
            .map_err(|e| Error::Protocol(format!("odpověď brokeru {method}: {e}")))
    }

    /// Účty, které broker zná (dřív přihlášené / registrované).
    pub async fn accounts(&self, ep: &Endpoints) -> Result<Vec<BrokerAccount>> {
        let request = serde_json::json!({
            "clientId": ep.client_id,
            "redirectUri": BROKER_REDIRECT,
        })
        .to_string();
        let json = self.call("getAccounts", &request).await?;
        let v: Value = serde_json::from_str(&json)
            .map_err(|e| Error::Protocol(format!("getAccounts není JSON: {e}")))?;
        match v.get("accounts") {
            Some(Value::Array(items)) => Ok(items.iter().cloned().map(BrokerAccount).collect()),
            _ => Err(Error::Auth(broker_error(&v))),
        }
    }

    /// Interaktivní přihlášení: broker otevře vlastní okno / workplace-join.
    pub async fn acquire_interactive(&self, ep: &Endpoints) -> Result<BrokerToken> {
        let request = TokenRequest {
            auth_parameters: AuthParameters {
                authority: authority(ep),
                client_id: &ep.client_id,
                redirect_uri: BROKER_REDIRECT,
                requested_scopes: vec![ep.skype_scope.clone()],
                username: None,
                account: None,
                prompt: Some("SELECT_ACCOUNT"),
                authorization_type: None,
                additional_query_parameters_for_authorization: Value::Object(Default::default()),
            },
        };
        let json = self
            .call("acquireTokenInteractively", &to_json(&request)?)
            .await?;
        parse_token_response(&json)
    }

    /// Tiché získání tokenu pro známý účet (pro další rozsahy i obnovu).
    pub async fn acquire_silent(
        &self,
        ep: &Endpoints,
        account: &BrokerAccount,
        scope: &str,
    ) -> Result<BrokerToken> {
        let request = TokenRequest {
            auth_parameters: AuthParameters {
                authority: authority(ep),
                client_id: &ep.client_id,
                redirect_uri: BROKER_REDIRECT,
                requested_scopes: vec![scope.to_owned()],
                username: account.username(),
                account: Some(&account.0),
                prompt: None,
                authorization_type: Some(SILENT_AUTHORIZATION_TYPE),
                additional_query_parameters_for_authorization: Value::Object(Default::default()),
            },
        };
        let json = self
            .call("acquireTokenSilently", &to_json(&request)?)
            .await?;
        parse_token_response(&json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_broker_token_in_seconds_and_ms() {
        let s = r#"{"brokerTokenResponse":{"accessToken":"a.b.c","idToken":"x.y.z",
            "expiresOn":1800000000,"account":{"username":"u@x.cz"}}}"#;
        let t = parse_token_response(s).unwrap();
        assert_eq!(t.tokens.access_token, "a.b.c");
        assert_eq!(t.tokens.id_token.as_deref(), Some("x.y.z"));
        assert_eq!(t.tokens.expires_at.timestamp(), 1800000000);
        assert_eq!(t.account.unwrap().username(), Some("u@x.cz"));

        let ms = r#"{"brokerTokenResponse":{"accessToken":"a","expiresOn":1800000000000}}"#;
        let t = parse_token_response(ms).unwrap();
        assert_eq!(t.tokens.expires_at.timestamp(), 1800000000);
        assert!(t.tokens.refresh_token.is_none());
    }

    #[test]
    fn credential_roundtrip() {
        let a = BrokerAccount(serde_json::json!({"username": "u@x.cz", "homeAccountId": "h"}));
        let stored = credential(&a);
        assert!(stored.starts_with("broker:"));
        assert_eq!(
            parse_credential(&stored).unwrap().username(),
            Some("u@x.cz")
        );
        // obyčejný refresh token není účet brokeru
        assert!(parse_credential("0.AXoA-refresh").is_none());
    }

    #[test]
    fn surfaces_broker_errors() {
        let e = parse_token_response(r#"{"error":{"code":53003,"context":"device"}}"#).unwrap_err();
        assert!(matches!(e, Error::Auth(_)));
        assert!(e.to_string().contains("53003"), "{e}");
        let e2 = parse_token_response(r#"{"errorDescription":"AADSTS50011"}"#).unwrap_err();
        assert!(e2.to_string().contains("AADSTS50011"));
    }

    #[test]
    fn builds_request_with_authparameters_wrapper() {
        let req = TokenRequest {
            auth_parameters: AuthParameters {
                authority: "https://login.microsoftonline.com/organizations".into(),
                client_id: "cid",
                redirect_uri: BROKER_REDIRECT,
                requested_scopes: vec!["scope/.default".into()],
                username: Some("u@x.cz"),
                account: None,
                prompt: Some("SELECT_ACCOUNT"),
                authorization_type: None,
                additional_query_parameters_for_authorization: Value::Object(Default::default()),
            },
        };
        let v: Value = serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
        assert_eq!(v["authParameters"]["clientId"], "cid");
        assert_eq!(v["authParameters"]["requestedScopes"][0], "scope/.default");
        assert_eq!(v["authParameters"]["prompt"], "SELECT_ACCOUNT");
        assert!(v["authParameters"].get("account").is_none());
    }
}
