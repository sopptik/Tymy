//! `tymy-cli` – vývojářský nástroj pro ověření a ladění protokolu Teams.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, Utc};
use clap::{Parser, Subcommand};
use tymy_api::{Http, TeamsBackend, auth, complete_login};
use tymy_core::{
    AccountKind, ChatBackend, Conversation, ConversationId, Error, Event, Message, MessageKind,
    text::html_to_plain,
};

use tymy_config::{AccountRecord, Config};

#[derive(Parser)]
#[command(
    name = "tymy-cli",
    version,
    about = "Vývojářské CLI klienta Tymy (Teams pro Linux)"
)]
struct Cli {
    /// Účet: pořadí (od 1), e-mail nebo id. Výchozí je první účet.
    #[arg(short, long, global = true)]
    account: Option<String>,
    /// Vypisovat surová data jako JSON.
    #[arg(long, global = true)]
    json: bool,
    /// Podrobné logování (-v debug, -vv trace včetně zredigovaných těl odpovědí).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Přihlásí účet pomocí kódu zadaného v prohlížeči.
    Login {
        /// Osobní Microsoft účet (Teams free) místo pracovního/školního.
        #[arg(long)]
        personal: bool,
        /// Konkrétní tenant (id nebo doména), pokud výchozí „organizations“ nestačí.
        #[arg(long, conflicts_with = "personal")]
        tenant: Option<String>,
    },
    /// Vypíše přihlášené účty.
    Accounts,
    /// Odhlásí účet a smaže jeho uložené přihlášení.
    Logout,
    /// Seznam chatů.
    Chats {
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: usize,
    },
    /// Historie zpráv chatu.
    Messages {
        /// Id konverzace nebo pořadí z výpisu `chats`.
        chat: String,
        /// Kolik stránek historie načíst.
        #[arg(short, long, default_value_t = 1)]
        pages: usize,
    },
    /// Odešle textovou zprávu.
    Send {
        /// Id konverzace nebo pořadí z výpisu `chats`.
        chat: String,
        /// Text zprávy.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
    /// Sleduje události v reálném čase (Ctrl+C ukončí).
    Watch,
    /// Stav (přítomnost) uživatelů; bez MRI vlastní stav.
    Presence {
        /// MRI uživatelů (`8:orgid:<id>`).
        users: Vec<String>,
        /// Ručně nastaví vlastní stav: available, busy, dnd, brb, away, offline.
        #[arg(long)]
        set: Option<String>,
        /// Zruší ručně nastavený stav.
        #[arg(long)]
        reset: bool,
    },
    /// Zkouška signalizace hovoru: testovací hovor s echo botem bez médií (nikoho neruší).
    CallProbe {
        /// Kolik sekund čekat na události hovoru před zavěšením.
        #[arg(long, default_value_t = 8)]
        listen: u64,
    },
    /// Ladění: získá přihlašovací údaje k relay serverům médií (vypíše jen, zda se to povedlo).
    Turn,
    /// Zkušební hovor s echo botem i se zvukem: posílá testovací tón (nebo mikrofon)
    /// a měří, co se vrací. Nikoho neruší.
    EchoCall {
        /// Délka hovoru v sekundách.
        #[arg(long, default_value_t = 30)]
        seconds: u64,
        /// Mikrofon a reproduktor místo testovacího tónu a měření.
        #[arg(long)]
        live: bool,
        /// Nevolat, jen vypsat nabídku SDP v podobě pro server (obsahuje vlastní IP adresy).
        #[arg(long)]
        dry_run: bool,
        /// Nabídnout i obraz (testovací obrazec, nebo kamera s `--live`).
        #[arg(long)]
        video: bool,
    },
    /// Ladění: požadavek na službu přítomnosti (`ups`), vypíše stav a tělo odpovědi.
    Ups {
        /// GET, PUT, POST, DELETE.
        method: String,
        /// Cesta za `…/v1/`, např. `me/forceavailability/`.
        path: String,
        /// Tělo požadavku (JSON).
        body: Option<String>,
        /// Přímo na presence.teams.microsoft.com místo přes teams.microsoft.com/ups.
        #[arg(long)]
        direct: bool,
    },
    /// Ladění: systémový microsoft-identity-broker (D-Bus). Bez voleb vypíše, zda běží
    /// a jaké účty zná; `--login` zkusí interaktivní přihlášení a vypíše jen nároky tokenu.
    Broker {
        #[arg(long)]
        login: bool,
        /// Tiché získání tokenu pro první známý účet (bez okna); volitelně pro daný rozsah.
        #[arg(long)]
        silent: bool,
        #[arg(long)]
        scope: Option<String>,
        /// Tenant (id nebo doména) pro autoritu; jinak `organizations`.
        #[arg(long)]
        tenant: Option<String>,
    },
    /// Ladění: stáhne profilovou fotku (bez MRI vlastní) a vypíše jen velikost a typ.
    Photo { mri: Option<String> },
    /// Ladění: získá access token pro rozsah a vypíše jen jeho nároky (aud, scp, appid).
    Token {
        /// Rozsah, např. `https://outlook.office.com/.default`.
        scope: String,
    },
    /// Ladění: GET na Microsoft Graph (`/v1.0/...`), vypíše jen klíče a typy odpovědi.
    Graph {
        /// Cesta včetně query, např. `/v1.0/me/events?$top=1&$select=id`.
        path: String,
    },
    /// Vypíše události kalendáře na příštích N dní.
    Calendar {
        /// Kolik dní dopředu (od dnešní půlnoci UTC).
        #[arg(short, long, default_value_t = 7)]
        days: i64,
        /// Ladění: ověří (jen čtením), že Graph zná id událostí z kalendáře Teams.
        #[arg(long)]
        check_graph: bool,
    },
    /// Ladění: surový GET na chat službu, např. `/v1/users/ME/conversations?pageSize=1`.
    Raw {
        /// Cesta včetně query, začíná `/`.
        path: String,
    },
    /// Ladění: požadavek na middle tier, např. `mt GET beta/users/...`.
    Mt {
        /// HTTP metoda (GET, POST, …).
        method: String,
        /// Cesta relativní k `…/api/mt/<region>/`.
        path: String,
        /// Volitelné JSON tělo.
        body: Option<String>,
    },
    /// Stáhne médium (obrázek) vložené do zprávy.
    Media {
        /// URL z atributu `src` obrázku (…asm.skype.com/…).
        url: String,
        /// Kam uložit.
        #[arg(short, long)]
        output: std::path::PathBuf,
    },
    /// Ladění: nahraje obrázek do media služby (AMS) s právem čtení pro chat. Zprávu
    /// NEODESÍLÁ; vypíše id objektu.
    Upload {
        /// Id chatu, který má mít k obrázku přístup.
        conversation: String,
        /// Soubor s obrázkem.
        file: std::path::PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    init_logging(cli.verbose);
    let mut config = Config::load()?;

    match cli.command {
        Command::Login { personal, tenant } => login(&mut config, personal, tenant).await,
        Command::Accounts => {
            for (i, a) in config.accounts.accounts.iter().enumerate() {
                println!("{:>2}. {}", i + 1, a.label());
            }
            Ok(())
        }
        Command::Logout => {
            let record = config.find(cli.account.as_deref())?.clone();
            let store = auth::SecretServiceStore::new().await?;
            auth::CredentialStore::delete(&store, &record.id).await?;
            if let Some(dirs) = directories::ProjectDirs::from("", "", "tymy") {
                let path = dirs.data_dir().join("cache.sqlite");
                if path.exists() {
                    tymy_store::Store::open(&path, &store.cache_key().await?)?
                        .forget_account(&record.id)?;
                }
            }
            config.accounts.accounts.retain(|a| a.id != record.id);
            config.save()?;
            println!("Odhlášen: {}", record.label());
            Ok(())
        }
        Command::Chats { limit } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let convs = visible_conversations(&backend).await?;
            if cli.json {
                return print_json(&convs.iter().take(limit).collect::<Vec<_>>());
            }
            for (i, c) in convs.iter().take(limit).enumerate() {
                print_conversation(i + 1, c);
            }
            Ok(())
        }
        Command::Messages { chat, pages } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let id = resolve_chat(&backend, &chat).await?;
            let mut all = Vec::new();
            let mut cursor: Option<String> = None;
            for _ in 0..pages.max(1) {
                let page = backend.messages(&id, cursor.as_deref()).await?;
                all.extend(page.messages);
                cursor = page.older;
                if cursor.is_none() {
                    break;
                }
            }
            all.reverse(); // od nejstarší
            if cli.json {
                return print_json(&all);
            }
            for m in &all {
                print_message(m, false);
            }
            Ok(())
        }
        Command::Send { chat, text } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let id = resolve_chat(&backend, &chat).await?;
            let sent = backend.send_text(&id, &text.join(" ")).await?;
            println!("Odesláno (clientmessageid {})", sent.client_message_id);
            Ok(())
        }
        Command::Raw { path } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            print_json(&backend.raw_get(&path).await?)
        }
        Command::Mt { method, path, body } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let method: tymy_api::Method = method
                .to_ascii_uppercase()
                .parse()
                .context("neplatná HTTP metoda")?;
            let body: Option<serde_json::Value> = body
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .context("tělo není platný JSON")?;
            print_json(&backend.mt_request(method, &path, body.as_ref()).await?)
        }
        Command::Media { url, output } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let bytes = backend.fetch_media(&url).await?;
            std::fs::write(&output, &bytes)
                .with_context(|| format!("zápis {}", output.display()))?;
            println!("Uloženo {} B do {}", bytes.len(), output.display());
            Ok(())
        }
        Command::Upload { conversation, file } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let bytes =
                std::fs::read(&file).with_context(|| format!("čtení {}", file.display()))?;
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "obrazek.png".into());
            let id = backend
                .upload_image(&conversation.as_str().into(), &bytes, &name)
                .await?;
            println!("Nahráno: {id}");
            Ok(())
        }
        Command::Graph { path } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let v = backend.graph_get(&path).await?;
            println!("{}", serde_json::to_string_pretty(&shape(&v))?);
            Ok(())
        }
        Command::Presence { users, set, reset } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            if let Some(name) = set {
                use tymy_core::Availability as A;
                let a = match name.as_str() {
                    "available" => A::Available,
                    "busy" => A::Busy,
                    "dnd" => A::DoNotDisturb,
                    "brb" => A::BeRightBack,
                    "away" => A::Away,
                    "offline" => A::Offline,
                    other => anyhow::bail!("neznámý stav: {other}"),
                };
                backend.set_status(Some(a)).await?;
            } else if reset {
                backend.set_status(None).await?;
            }
            let users: Vec<tymy_core::UserId> = if users.is_empty() {
                vec![tymy_core::UserId(format!(
                    "8:orgid:{}",
                    backend.profile().await?.account_id.as_str()
                ))]
            } else {
                users.into_iter().map(tymy_core::UserId).collect()
            };
            for (user, p) in backend.presence(&users).await? {
                println!(
                    "{user}: {} ({:?}, {:?})",
                    p.label(),
                    p.availability,
                    p.activity
                );
            }
            Ok(())
        }
        Command::CallProbe { listen } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let report = backend.call_probe(Duration::from_secs(listen)).await?;
            for line in &report.steps {
                println!("{line}");
            }
            println!(
                "Výsledek: {}",
                if report.accepted {
                    "server hovor přijal (signalizace funguje)"
                } else {
                    "server hovor nepřijal"
                }
            );
            Ok(())
        }
        Command::Turn => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let c = backend.turn_credentials().await?;
            println!("údaje k relay serverům získány ({} adres)", c.urls().len());
            Ok(())
        }
        Command::EchoCall {
            seconds,
            live,
            dry_run,
            video,
        } => {
            let video = video.then_some(if live {
                tymy_media::VideoSource::Camera
            } else {
                tymy_media::VideoSource::TestPattern
            });
            let backend = Arc::new(backend(&config, cli.account.as_deref()).await?);
            if dry_run {
                use tymy_core::Media;
                let turn = backend.turn_credentials().await?.urls();
                let media = tymy_media::GstMedia::new(tymy_media::Config {
                    turn,
                    source: tymy_media::Source::TestTone,
                    sink: tymy_media::Sink::Meter,
                    video,
                })?;
                print!("{}", tymy_api::sdp::to_ms(&media.offer().await?));
                return Ok(());
            }
            echo_call(backend, Duration::from_secs(seconds), live, video).await
        }
        Command::Ups {
            method,
            path,
            body,
            direct,
        } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let method: tymy_api::Method = method.to_uppercase().parse()?;
            let body = body.map(|b| serde_json::from_str(&b)).transpose()?;
            let (status, text) = backend
                .ups_debug(method, &path, body.as_ref(), direct)
                .await?;
            println!("{status} {text}");
            Ok(())
        }
        Command::Broker {
            login,
            silent,
            scope,
            tenant,
        } => {
            let authority = tenant.map(|t| format!("https://login.microsoftonline.com/{t}"));
            let ep = config.endpoints(AccountKind::Work, authority.as_deref());
            let broker = auth::Broker::connect().await?;
            if !broker.available().await {
                println!(
                    "microsoft-identity-broker v D-Bus relaci neběží \
                     (balíček microsoft-identity-broker z packages.microsoft.com)"
                );
                return Ok(());
            }
            println!("broker: běží");
            let accounts = match broker.accounts(&ep).await {
                Ok(accounts) => {
                    println!("účty: {}", accounts.len());
                    for a in &accounts {
                        println!("  - {}", a.username().unwrap_or("(bez jména)"));
                    }
                    accounts
                }
                Err(e) => {
                    println!("getAccounts: {e}");
                    vec![]
                }
            };
            if silent {
                let account = accounts
                    .first()
                    .ok_or_else(|| anyhow::anyhow!("broker nezná žádný účet"))?;
                let scope = scope.unwrap_or_else(|| ep.skype_scope.clone());
                let t = broker.acquire_silent(&ep, account, &scope).await?;
                let c = tymy_api::auth::Claims::decode(&t.tokens.access_token)?;
                println!("tiše získán token");
                println!("aud:   {}", c.aud.as_deref().unwrap_or("-"));
                println!("scp:   {}", c.scp.as_deref().unwrap_or("-"));
                println!("vyprší: {}", t.tokens.expires_at);
            }
            if login {
                let t = broker.acquire_interactive(&ep).await?;
                let c = tymy_api::auth::Claims::decode(&t.tokens.access_token)?;
                println!("přihlášeno přes broker");
                println!("aud:   {}", c.aud.as_deref().unwrap_or("-"));
                println!("appid: {}", c.appid.as_deref().unwrap_or("-"));
                println!("tid:   {}", c.tid.as_deref().unwrap_or("-"));
                println!("scp:   {}", c.scp.as_deref().unwrap_or("-"));
                println!("vyprší: {}", t.tokens.expires_at);
            }
            Ok(())
        }
        Command::Photo { mri } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let mri = match mri {
                Some(m) => m,
                None => format!("8:orgid:{}", backend.profile().await?.account_id),
            };
            match backend.user_photo(&tymy_core::UserId(mri)).await? {
                Some(b) => {
                    let kind = match b.as_slice() {
                        [0xFF, 0xD8, ..] => "jpeg",
                        [0x89, b'P', ..] => "png",
                        _ => "?",
                    };
                    println!("fotka: {} B, {kind}", b.len());
                }
                None => println!("bez fotky"),
            }
            Ok(())
        }
        Command::Token { scope } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let token = backend.access_token(&scope).await?;
            let c = tymy_api::auth::Claims::decode(&token)?;
            println!("aud:   {}", c.aud.as_deref().unwrap_or("-"));
            println!("appid: {}", c.appid.as_deref().unwrap_or("-"));
            println!("scp:   {}", c.scp.as_deref().unwrap_or("-"));
            Ok(())
        }
        Command::Calendar { days, check_graph } => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            let from = chrono::Utc::now()
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .expect("platný čas")
                .and_utc();
            let events = backend
                .calendar(from, from + chrono::Duration::days(days))
                .await?;
            for e in events {
                if check_graph {
                    let path = tymy_api::graph::event_path(&e.id, "?$select=id");
                    match backend.graph_get(&path).await {
                        Ok(v) => println!(
                            "Graph zná událost: {}",
                            if v.get("id").and_then(|i| i.as_str()) == Some(e.id.as_str()) {
                                "ano, stejné id"
                            } else {
                                "ano, jiné id"
                            }
                        ),
                        Err(err) => println!("Graph událost nenašel: {err}"),
                    }
                }
                let start = e.start.with_timezone(&chrono::Local);
                let end = e.end.with_timezone(&chrono::Local);
                let flags = [
                    (e.all_day, "celý den"),
                    (e.cancelled, "zrušeno"),
                    (e.join_url.is_some(), "online"),
                ]
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, f)| *f)
                .collect::<Vec<_>>()
                .join(", ");
                println!(
                    "{}–{}  {}  [{:?}{}{}]",
                    start.format("%a %-d. %-m. %H:%M"),
                    end.format("%H:%M"),
                    e.subject,
                    e.response,
                    if flags.is_empty() { "" } else { "; " },
                    flags
                );
            }
            Ok(())
        }
        Command::Watch => {
            let backend = backend(&config, cli.account.as_deref()).await?;
            watch(&backend, cli.json).await
        }
    }
}

fn init_logging(verbose: u8) {
    let default = match verbose {
        0 => "warn",
        1 => "info,tymy_api=debug",
        _ => "info,tymy_api=trace",
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

async fn login(config: &mut Config, personal: bool, tenant: Option<String>) -> Result<()> {
    let kind = if personal {
        AccountKind::Personal
    } else {
        AccountKind::Work
    };
    let authority = tenant.map(|t| format!("https://login.microsoftonline.com/{t}"));
    let ep = config.endpoints(kind, authority.as_deref());
    let http = Http::new()?;
    let store = auth::SecretServiceStore::new()
        .await
        .context("Secret Service (GNOME Keyring/KWallet) není dostupná")?;

    let code = auth::start_device_code(&http, &ep).await?;
    match &code.message {
        Some(m) => eprintln!("{m}"),
        None => eprintln!(
            "Otevřete {} a zadejte kód {}",
            code.verification_uri, code.user_code
        ),
    }
    let tokens = auth::poll_device_code(&http, &ep, &code).await?;
    let profile = complete_login(kind, &tokens, &store).await?;

    // Ověříme, že výměna za skypetoken funguje hned, ne až při prvním použití.
    let record = AccountRecord::from_profile(&profile, authority);
    config.upsert(record.clone());
    config.save()?;
    let backend = TeamsBackend::new(profile, ep, http, Arc::new(store));
    let session = backend
        .session()
        .await
        .context("přihlášení proběhlo, ale výměna za skypetoken selhala")?;
    println!("Přihlášen: {}", record.label());
    println!("Chat služba: {}", session.chat_service);
    Ok(())
}

async fn backend(config: &Config, selector: Option<&str>) -> Result<TeamsBackend> {
    let record = config.find(selector)?;
    let ep = config.endpoints(record.kind, record.authority.as_deref());
    let store = auth::SecretServiceStore::new().await?;
    Ok(TeamsBackend::new(
        record.profile(),
        ep,
        Http::new()?,
        Arc::new(store),
    ))
}

/// Chaty bez kanálů týmů a systémových vláken.
async fn visible_conversations(backend: &TeamsBackend) -> Result<Vec<Conversation>> {
    Ok(backend
        .conversations()
        .await?
        .into_iter()
        .filter(Conversation::is_chat)
        .collect())
}

async fn resolve_chat(backend: &TeamsBackend, chat: &str) -> Result<ConversationId> {
    if let Ok(i) = chat.parse::<usize>() {
        let convs = visible_conversations(backend).await?;
        let c = i
            .checked_sub(1)
            .and_then(|i| convs.get(i))
            .with_context(|| format!("chat č. {i} neexistuje (je jich {})", convs.len()))?;
        return Ok(c.id.clone());
    }
    if !chat.contains(':') {
        bail!("{chat:?} není id konverzace (např. 19:…@thread.v2) ani pořadí");
    }
    Ok(chat.into())
}

/// Zkušební hovor s echo botem se skutečnými médii (viz `Command::EchoCall`).
async fn echo_call(
    backend: Arc<TeamsBackend>,
    length: Duration,
    live: bool,
    video: Option<tymy_media::VideoSource>,
) -> Result<()> {
    use tymy_media::{Config, GstMedia, Sink, Source};
    let turn = backend.turn_credentials().await?.urls();
    let (source, sink) = if live {
        (Source::Microphone, Sink::Speaker)
    } else {
        (Source::TestTone, Sink::Meter)
    };
    let media = Arc::new(GstMedia::new(Config {
        turn,
        source,
        sink,
        video,
    })?);
    // události (odpověď serveru, stav hovoru) chodí trouterem; ten musí běžet celou dobu
    let ended = Arc::new(tokio::sync::Notify::new());
    let poller = {
        let backend = backend.clone();
        let ended = ended.clone();
        tokio::spawn(async move {
            loop {
                match backend.poll_events().await {
                    Ok(events) => {
                        for e in events.iter().filter(|e| {
                            matches!(e, Event::CallState { .. } | Event::CallEnded { .. })
                        }) {
                            print_event(e);
                            if matches!(
                                e,
                                Event::CallState {
                                    state: tymy_core::CallState::Ended { .. },
                                    ..
                                }
                            ) {
                                ended.notify_one();
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("trouter: {e}");
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                }
            }
        })
    };
    // spojení pro hovory naběhne až po spojení pro zprávy
    let started = std::time::Instant::now();
    while !backend.calls_ready().await {
        if started.elapsed() > Duration::from_secs(20) {
            poller.abort();
            bail!("služba hovorů se nepřipojila");
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let call_id = match backend
        .start_call(tymy_core::CallTarget::EchoBot, media.clone())
        .await
    {
        Ok(id) => id,
        Err(e) => {
            poller.abort();
            return Err(e.into());
        }
    };
    println!(
        "hovor zahájen, trvá {} s (Ctrl+C dřív zavěsí)",
        length.as_secs()
    );
    let end = tokio::time::Instant::now() + length;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(end) => break,
            _ = tokio::signal::ctrl_c() => break,
            _ = ended.notified() => break,
            _ = tokio::time::sleep(Duration::from_secs(3)) => {
                let s = media.stats().await;
                println!(
                    "odesláno {} paketů, přijato {}, hlasitost přijatého zvuku {}, snímků obrazu {}",
                    s.packets_sent,
                    s.packets_received,
                    s.recent_db.map_or("ticho".into(), |d| format!("{d:.0} dB")),
                    s.video_frames,
                );
            }
        }
    }
    let s = media.stats().await;
    if let Err(e) = backend.hang_up(&call_id).await {
        eprintln!("zavěšení: {e}");
    }
    media.stop();
    poller.abort();
    println!(
        "Výsledek: odesláno {} paketů, přijato {}, slyšitelný zvuk {} × 100 ms",
        s.packets_sent, s.packets_received, s.loud_samples
    );
    if s.packets_received == 0 || s.loud_samples == 0 {
        bail!("ze serveru nepřišel žádný zvuk");
    }
    Ok(())
}

async fn watch(backend: &TeamsBackend, json: bool) -> Result<()> {
    eprintln!("Sleduji události, Ctrl+C ukončí…");
    // vlastní stav jako minimum, ať je vidět, že kanál žije
    let me = tymy_core::UserId(format!(
        "8:orgid:{}",
        backend.profile().await?.account_id.as_str()
    ));
    backend.watch_presence(&[me]).await?;
    let mut backoff = Duration::from_secs(1);
    loop {
        let result = tokio::select! {
            r = backend.poll_events() => r,
            _ = tokio::signal::ctrl_c() => return Ok(()),
        };
        match result {
            Ok(events) => {
                backoff = Duration::from_secs(1);
                for e in events {
                    if json {
                        println!("{}", serde_json::to_string(&e)?);
                    } else {
                        print_event(&e);
                    }
                }
            }
            Err(e @ Error::ReauthRequired(_)) => return Err(e.into()),
            Err(e) => {
                let wait = match &e {
                    Error::RateLimited {
                        retry_after: Some(d),
                    } => *d,
                    _ => backoff,
                };
                eprintln!("! {e} (další pokus za {}s)", wait.as_secs());
                tokio::time::sleep(wait).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn local_time(t: Option<DateTime<Utc>>) -> String {
    match t {
        Some(t) => {
            let t = t.with_timezone(&Local);
            if t.date_naive() == Local::now().date_naive() {
                t.format("%H:%M").to_string()
            } else {
                t.format("%d.%m. %H:%M").to_string()
            }
        }
        None => "—".into(),
    }
}

fn preview(html: &str, max: usize) -> String {
    let plain = html_to_plain(html).replace('\n', " ");
    if plain.chars().count() > max {
        format!("{}…", plain.chars().take(max).collect::<String>())
    } else {
        plain
    }
}

fn print_conversation(i: usize, c: &Conversation) {
    let unread = if c.has_unread() { "●" } else { " " };
    let last = c
        .last_message
        .as_ref()
        .filter(|m| m.is_user_content())
        .map(|m| preview(&m.content, 60))
        .unwrap_or_default();
    println!(
        "{i:>3}. {unread} {:<12} {}  {}\n       {}",
        local_time(c.last_activity),
        c.display_title(),
        last,
        c.id
    );
}

fn print_message(m: &Message, with_chat: bool) {
    let who = m.sender_name.as_deref().unwrap_or("?");
    let chat = if with_chat {
        format!("[{}] ", m.conversation_id)
    } else {
        String::new()
    };
    let time = local_time(m.arrived_at.or(m.composed_at));
    if m.deleted {
        println!("{chat}{time} {who}: (smazáno)");
        return;
    }
    match &m.kind {
        MessageKind::Event(t) | MessageKind::Unknown(t) => println!("{chat}{time} · {t}"),
        _ => {
            let edited = if m.edited_at.is_some() {
                " (upraveno)"
            } else {
                ""
            };
            println!("{chat}{time} {who}: {}{edited}", html_to_plain(&m.content));
        }
    }
    for a in &m.attachments {
        println!("        📎 {} {}", a.name, a.url.as_deref().unwrap_or(""));
    }
}

fn print_event(e: &Event) {
    match e {
        Event::NewMessage(m) => print_message(m, true),
        Event::MessageUpdated(m) => {
            print!("(změna) ");
            print_message(m, true);
        }
        Event::ConversationUpdated(id) => println!("· konverzace změněna: {id}"),
        Event::Presence(list) => {
            for (user, p) in list {
                println!("· stav {user}: {}", p.label());
            }
        }
        Event::Typing {
            conversation_id,
            user,
            active,
        } => println!(
            "· {} {} v {conversation_id}",
            user.as_ref().map(|u| u.as_str()).unwrap_or("někdo"),
            if *active { "píše" } else { "dopsal" }
        ),
        Event::Connected { messaging } => {
            println!(
                "· připojeno (oznámení o zprávách: {})",
                if *messaging { "ano" } else { "ne" }
            )
        }
        Event::IncomingCall(c) => println!(
            "· 📞 volá {} ({}){}",
            c.from_name.as_deref().unwrap_or("?"),
            c.from,
            if c.group { ", skupinový hovor" } else { "" }
        ),
        Event::CallState { state, .. } => println!("· hovor: {state:?}"),
        Event::CallEnded { elsewhere, .. } => println!(
            "· hovor skončil{}",
            if *elsewhere { " (přijat jinde)" } else { "" }
        ),
        Event::Unknown { resource_type, .. } => {
            tracing::debug!(%resource_type, "neznámá událost");
        }
    }
}

/// Tvar JSON odpovědi bez hodnot (ladění bez osobních údajů): klíče, typy, délky řetězců.
fn shape(v: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), shape(v))).collect()),
        Value::Array(a) => Value::Array(a.iter().take(2).map(shape).collect()),
        Value::String(s) => Value::String(format!("<{} zn.>", s.chars().count())),
        other => other.clone(),
    }
}
