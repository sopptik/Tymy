use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Typ Microsoft účtu. Liší se přihlašováním i hostiteli API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    /// Pracovní nebo školní účet (Microsoft 365, Entra ID), teams.microsoft.com
    Work,
    /// Osobní Microsoft účet (Teams free), teams.live.com
    Personal,
}

impl fmt::Display for AccountKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AccountKind::Work => "work",
            AccountKind::Personal => "personal",
        })
    }
}

macro_rules! string_id {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self(s)
            }
        }
    };
}

string_id!(
    /// Lokální identifikátor účtu (stabilní, např. object id uživatele z tokenu).
    AccountId
);
string_id!(
    /// MRI uživatele, např. `8:orgid:<uuid>` nebo `8:live:<jméno>`.
    UserId
);
string_id!(
    /// Id konverzace, např. `19:<...>@unq.gbl.spaces` nebo `19:<...>@thread.v2`.
    ConversationId
);
string_id!(
    /// Serverové id zprávy (milisekundový timestamp jako řetězec).
    MessageId
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversationKind {
    OneOnOne,
    Group,
    /// Kanál týmu; v první verzi jen pro čtení nebo skrytý.
    Channel,
    /// Chat schůzky.
    Meeting,
    /// Systémové konverzace (notifikace, "48:" vlákna apod.).
    System,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: ConversationId,
    pub kind: ConversationKind,
    /// Název skupinového chatu; u 1:1 obvykle chybí a jméno se odvozuje z členů.
    pub topic: Option<String>,
    pub last_message: Option<Message>,
    pub last_activity: Option<DateTime<Utc>>,
    /// Id poslední přečtené zprávy (consumption horizon).
    pub read_up_to: Option<MessageId>,
    /// U kanálů: tým, do kterého kanál patří.
    #[serde(default)]
    pub team: Option<TeamRef>,
}

/// Odkaz na tým (kořenové vlákno týmu je zároveň jeho obecný kanál).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamRef {
    /// Id kořenového vlákna týmu.
    pub id: ConversationId,
    /// Název týmu; známe ho jen u kořenového vlákna.
    pub name: Option<String>,
}

impl Conversation {
    /// Zobrazovat v seznamu chatů? (Skype-like: bez kanálů týmů a systémových vláken.)
    pub fn is_chat(&self) -> bool {
        !matches!(
            self.kind,
            ConversationKind::Channel | ConversationKind::System
        )
    }

    pub fn has_unread(&self) -> bool {
        match (&self.last_message, &self.read_up_to) {
            (Some(last), Some(read)) => message_id_newer(&last.id, read),
            (Some(_), None) => true,
            _ => false,
        }
    }

    /// Text vhodný pro zobrazení v seznamu chatů.
    pub fn display_title(&self) -> String {
        if let Some(t) = self.topic.as_deref().filter(|t| !t.trim().is_empty()) {
            return t.to_owned();
        }
        if let Some(name) = self
            .last_message
            .as_ref()
            .and_then(|m| m.sender_name.as_deref())
            .filter(|n| !n.is_empty())
        {
            return name.to_owned();
        }
        self.id.to_string()
    }
}

/// Id zpráv jsou čísla (ms timestamp); porovnává se numericky, při chybě lexikálně.
fn message_id_newer(a: &MessageId, b: &MessageId) -> bool {
    match (a.0.parse::<u64>(), b.0.parse::<u64>()) {
        (Ok(a), Ok(b)) => a > b,
        _ => a.0 > b.0,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageKind {
    /// Prostý text.
    Text,
    /// HTML obsah (výchozí formát Teams).
    RichText,
    /// Systémová událost (přidání člena, hovor, změna názvu, ...); obsahuje původní typ.
    Event(String),
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    pub conversation_id: ConversationId,
    /// Id přidělené klientem při odeslání; slouží k párování lokálně odeslané zprávy s ozvěnou ze serveru.
    pub client_message_id: Option<String>,
    pub sender: Option<UserId>,
    pub sender_name: Option<String>,
    pub kind: MessageKind,
    /// Surový obsah (HTML u `RichText`).
    pub content: String,
    pub composed_at: Option<DateTime<Utc>>,
    pub arrived_at: Option<DateTime<Utc>>,
    pub edited_at: Option<DateTime<Utc>>,
    pub deleted: bool,
    pub attachments: Vec<Attachment>,
    /// Reakce (👍, ❤️, …); `default` kvůli starším záznamům v cache.
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    /// Zmínění lidé (`properties.mentions`); `default` kvůli starším záznamům v cache.
    #[serde(default)]
    pub mentions: Vec<MessageMention>,
}

/// Kam až má člen chatu přečteno (z `consumptionhorizons` vlákna).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadHorizon {
    pub user: UserId,
    /// Id poslední přečtené zprávy (číselné id zprávy chat služby).
    pub last_read: u64,
}

/// Zmínka v přijaté zprávě: `itemid` úseku v HTML → osoba.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageMention {
    pub item_id: String,
    pub mri: UserId,
    pub name: Option<String>,
}

/// Jedna reakce na zprávu a kdo ji dal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    /// Klíč z Teams: `like`, `heart`, … nebo `1f44d_thumbsup` (kód emoji + název).
    pub key: String,
    pub users: Vec<UserId>,
}

impl Reaction {
    /// Emoji pro zobrazení; neznámý klíč vrátí tak, jak je.
    pub fn emoji(&self) -> String {
        let fixed = match self.key.as_str() {
            "like" => "👍",
            "heart" => "❤️",
            "laugh" => "😆",
            "surprised" => "😮",
            "sad" => "😢",
            "angry" => "😠",
            _ => "",
        };
        if !fixed.is_empty() {
            return fixed.into();
        }
        // `1f44d_thumbsup`, `1f1e8-1f1ff_flag` → znaky z hex kódů před podtržítkem
        let code = self.key.split('_').next().unwrap_or_default();
        let chars: Option<String> = code
            .split('-')
            .map(|h| u32::from_str_radix(h, 16).ok().and_then(char::from_u32))
            .collect();
        match chars {
            Some(c) if !c.is_empty() && code.len() >= 4 => c,
            _ => self.key.clone(),
        }
    }
}

impl Message {
    pub fn is_user_content(&self) -> bool {
        matches!(self.kind, MessageKind::Text | MessageKind::RichText)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    /// Odkaz pro stažení / otevření (SharePoint/OneDrive u pracovních účtů, AMS u osobních).
    pub url: Option<String>,
    pub size: Option<u64>,
    /// Typ souboru, jak ho uvádí server (např. přípona `pdf`).
    pub file_type: Option<String>,
}

/// Osoba z adresáře nebo z externího hledání.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub mri: UserId,
    pub display_name: String,
    pub email: Option<String>,
    pub job_title: Option<String>,
    pub department: Option<String>,
    pub company: Option<String>,
    /// Mimo vlastní organizaci (federovaný nebo osobní účet).
    pub external: bool,
}

impl Person {
    /// Object id z MRI `8:orgid:<oid>`.
    pub fn object_id(&self) -> Option<&str> {
        self.mri.as_str().strip_prefix("8:orgid:")
    }

    /// Doplňující řádek pro zobrazení (pozice · oddělení · e-mail).
    pub fn subtitle(&self) -> String {
        [&self.job_title, &self.department, &self.email]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// Id 1:1 chatu dvou uživatelů organizace: `19:<oid>_<oid>@unq.gbl.spaces`,
/// object id seřazená vzestupně (pozorováno na reálných chatech).
pub fn one_on_one_id(me: &str, other: &str) -> ConversationId {
    let (a, b) = if me <= other {
        (me, other)
    } else {
        (other, me)
    };
    ConversationId(format!("19:{a}_{b}@unq.gbl.spaces"))
}

/// Druhý účastník 1:1 chatu podle jeho id (`19:<oid1>_<oid2>@unq.gbl.spaces`), jako MRI.
pub fn one_on_one_peer(id: &ConversationId, me: &str) -> Option<UserId> {
    let pair = id
        .as_str()
        .strip_prefix("19:")?
        .strip_suffix("@unq.gbl.spaces")?;
    let (a, b) = pair.split_once('_')?;
    let other = if a == me {
        b
    } else if b == me {
        a
    } else {
        return None;
    };
    (!other.is_empty()).then(|| UserId(format!("8:orgid:{other}")))
}

#[cfg(test)]
mod peer_tests {
    use super::*;

    #[test]
    fn peer_from_one_on_one_id() {
        let id = one_on_one_id("bbb", "aaa");
        assert_eq!(one_on_one_peer(&id, "bbb").unwrap().as_str(), "8:orgid:aaa");
        assert_eq!(one_on_one_peer(&id, "aaa").unwrap().as_str(), "8:orgid:bbb");
        assert!(one_on_one_peer(&id, "ccc").is_none(), "nejsem účastník");
        assert!(one_on_one_peer(&"19:x@thread.v2".into(), "aaa").is_none());
    }
}

/// Událost doručená real-time kanálem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Event {
    NewMessage(Message),
    MessageUpdated(Message),
    ConversationUpdated(ConversationId),
    Typing {
        conversation_id: ConversationId,
        user: Option<UserId>,
        /// `false` = uživatel psát přestal (`Control/ClearTyping`).
        active: bool,
    },
    /// Real-time kanál je připojený; `messaging` = server na něj posílá i oznámení o zprávách
    /// (jinak jen stavy uživatelů a zprávy je třeba dál zjišťovat dotazem).
    Connected {
        messaging: bool,
    },
    /// Změna stavu (přítomnosti) uživatelů.
    Presence(Vec<(UserId, crate::Presence)>),
    /// Někdo volá (zvoní).
    IncomingCall(IncomingCall),
    /// Hovor skončil, než ho uživatel vyřídil (volající zavěsil, přijato jinde, vypršelo).
    CallEnded {
        call_id: String,
        /// Přijato na jiném zařízení uživatele.
        elsewhere: bool,
    },
    /// Změna stavu probíhajícího hovoru (odchozího nebo přijatého).
    CallState {
        call_id: String,
        state: CallState,
    },
    /// Událost, kterou zatím neumíme interpretovat. Necháváme surová data kvůli ladění protokolu.
    Unknown {
        resource_type: String,
        raw: serde_json::Value,
    },
}

/// Stav probíhajícího hovoru podle signalizace (stav médií hlásí implementace [`crate::Media`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallState {
    /// Odchozí: u protistrany zvoní.
    Ringing,
    /// Protistrana hovor přijala, média se spojují nebo běží.
    Connected,
    /// Nahrávání hovoru se spustilo (`true`) nebo skončilo.
    Recording { active: bool },
    /// Zpráva pro uživatele bez změny stavu (např. pozvaného se nepodařilo přidat).
    Info { text: String },
    /// Konec; `reason` = popis pro uživatele (prázdný = běžné zavěšení).
    Ended { reason: String },
}

/// Koho volat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallTarget {
    /// Testovací hovor s echo botem Teams.
    EchoBot,
    /// 1:1 hovor s člověkem (MRI).
    Person(UserId),
}

/// Příchozí hovor, který právě zvoní.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingCall {
    /// Id hovoru (pro odmítnutí a spárování s koncem).
    pub call_id: String,
    pub from: UserId,
    pub from_name: Option<String>,
    /// Skupinový hovor (pozvánka do hovoru více lidí).
    pub group: bool,
}

/// Výsledek odeslání zprávy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentMessage {
    pub client_message_id: String,
    /// Čas přijetí serverem, pokud ho server vrátil.
    pub arrived_at: Option<DateTime<Utc>>,
}

/// Zpráva k odeslání: text, vložené obrázky a případná odpověď na jinou zprávu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outgoing {
    /// Prostý text; implementace ho escapuje do HTML.
    pub text: String,
    pub images: Vec<OutgoingImage>,
    pub reply_to: Option<ReplyRef>,
    /// Lidé zmínění v textu jako „@Jméno“ (viz [`crate::text::compose_html`]).
    pub mentions: Vec<MentionRef>,
    /// Soubory z disku jako přílohy (nahrají se do OneDrive a nasdílí členům chatu).
    pub files: Vec<std::path::PathBuf>,
    /// Průběh nahrávání souborů (čte okno během odesílání).
    pub progress: UploadProgress,
}

/// Průběh nahrávání: kolik bajtů z kolika. Sdílený mezi odesíláním a oknem.
#[derive(Debug, Clone, Default)]
pub struct UploadProgress(std::sync::Arc<[std::sync::atomic::AtomicU64; 2]>);

impl UploadProgress {
    pub fn set_total(&self, total: u64) {
        self.0[1].store(total, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn set_done(&self, done: u64) {
        self.0[0].store(done, std::sync::atomic::Ordering::Relaxed);
    }

    /// Hotová část 0–100 %; `None`, dokud není známá celková velikost.
    pub fn percent(&self) -> Option<u8> {
        let done = self.0[0].load(std::sync::atomic::Ordering::Relaxed);
        let total = self.0[1].load(std::sync::atomic::Ordering::Relaxed);
        (total > 0).then(|| (done.min(total) * 100 / total) as u8)
    }
}

/// Průběh není součástí obsahu zprávy: dvě zprávy se liší jen tím, co se posílá.
impl PartialEq for UploadProgress {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for UploadProgress {}

/// Zmínka osoby v odesílané zprávě; v textu psacího pole je jako „@Jméno“.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionRef {
    pub mri: UserId,
    pub name: String,
}

/// Na co zpráva odpovídá (v Teams se posílá jako citace s náhledem).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyRef {
    pub message_id: MessageId,
    pub author: Option<UserId>,
    pub author_name: String,
    /// Zkrácený prostý text původní zprávy.
    pub preview: String,
}

/// Obrázek k odeslání (PNG/JPEG data a rozměry pro zobrazení).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingImage {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub filename: String,
}

/// Přihlášený uživatel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub account_id: AccountId,
    pub kind: AccountKind,
    pub display_name: Option<String>,
    pub username: Option<String>,
    pub tenant_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str) -> Message {
        Message {
            id: id.into(),
            conversation_id: "c".into(),
            client_message_id: None,
            sender: None,
            sender_name: Some("Alice".into()),
            kind: MessageKind::RichText,
            content: String::new(),
            composed_at: None,
            arrived_at: None,
            edited_at: None,
            deleted: false,
            attachments: vec![],
            reactions: vec![],
            mentions: vec![],
        }
    }

    #[test]
    fn one_on_one_id_is_sorted() {
        let id = one_on_one_id("dddd4444-eeee", "5555aaaa-ffff");
        assert_eq!(id.as_str(), "19:5555aaaa-ffff_dddd4444-eeee@unq.gbl.spaces");
        assert_eq!(one_on_one_id("5555aaaa-ffff", "dddd4444-eeee"), id);
    }

    #[test]
    fn reaction_emoji() {
        let r = |k: &str| {
            Reaction {
                key: k.into(),
                users: vec![],
            }
            .emoji()
        };
        assert_eq!(r("like"), "👍");
        assert_eq!(r("heart"), "❤️");
        assert_eq!(r("1f44d_thumbsup"), "👍");
        assert_eq!(r("1f1e8-1f1ff_flagczechia"), "🇨🇿");
        assert_eq!(r("yes-tone1"), "yes-tone1");
    }

    fn conv(last: Option<&str>, read: Option<&str>) -> Conversation {
        Conversation {
            id: "19:abc@unq.gbl.spaces".into(),
            kind: ConversationKind::OneOnOne,
            topic: None,
            last_message: last.map(msg),
            last_activity: None,
            read_up_to: read.map(Into::into),
            team: None,
        }
    }

    #[test]
    fn unread_compares_numerically() {
        assert!(conv(Some("1000"), Some("999")).has_unread());
        assert!(!conv(Some("1000"), Some("1000")).has_unread());
        // lexikálně by "999" > "1000", numericky ne
        assert!(!conv(Some("999"), Some("1000")).has_unread());
        assert!(conv(Some("1"), None).has_unread());
        assert!(!conv(None, None).has_unread());
    }

    #[test]
    fn title_falls_back_to_sender_then_id() {
        let mut c = conv(Some("1"), None);
        assert_eq!(c.display_title(), "Alice");
        c.topic = Some("  ".into());
        assert_eq!(c.display_title(), "Alice");
        c.topic = Some("Projekt".into());
        assert_eq!(c.display_title(), "Projekt");
        c.topic = None;
        c.last_message = None;
        assert_eq!(c.display_title(), "19:abc@unq.gbl.spaces");
    }
}
