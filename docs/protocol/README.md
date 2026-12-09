# Protokol Teams: pracovní poznámky

Tymy používá **interní, nedokumentovaná API** web klienta Teams. Tento dokument je
živý záznam toho, co víme, a hlavně co je potřeba ověřit. Všechny adresy
a identifikátory jsou v `crates/api/src/endpoints.rs` a dají se přepsat bez
rekompilace v `~/.config/tymy/endpoints.toml`:

```toml
[work]
# client_id = "..."
# authz_url = "..."
# redirect_uri = "http://localhost"   # přihlášení v prohlížeči, viz 1.

[personal]
# authority = "https://login.microsoftonline.com/consumers"
# client_id = "..."
# skype_scope = "..."
# authz_url = "..."
# chat_service = "..."
```

Legenda: ✅ ověřeno proti produkci · 🟡 převzato z veřejných zdrojů, neověřeno námi · ❓ hypotéza

## 1. Přihlášení

| Krok | Pracovní účet | Osobní účet |
|---|---|---|
| Autorita | `login.microsoftonline.com/organizations` ✅ | `login.microsoftonline.com/consumers` ❓ |
| Client id | `1fec8e78-bce4-4aaf-ab1b-5451cc387264` (Teams desktop) ✅ | stejné ❓ |
| Flow | device code (RFC 8628) ✅ | device code ❓ |
| Scope | `https://api.spaces.skype.com/.default` ✅ | `https://api.fl.spaces.skype.com/.default` ❓ |

Device code flow může být v organizaci zablokovaný podmíněným přístupem
(chyba `AADSTS50199`/`AADSTS53003` apod.). Pro ten případ je **přihlášení v prohlížeči**
(authorization code + PKCE, `crates/api/src/auth/browser.rs`) 🟡:

- `GET {autorita}/oauth2/v2.0/authorize?client_id&response_type=code&response_mode=query`
  `&redirect_uri&scope&code_challenge&code_challenge_method=S256&state&prompt=select_account`
  v systémovém prohlížeči,
- `POST {autorita}/oauth2/v2.0/token` s `grant_type=authorization_code`, `code`, `redirect_uri`,
  `code_verifier`, `scope`.
- Návratová adresa (`redirect_uri` v `endpoints.toml`): výchozí `http://localhost` ✅
  (port se doplní, kód převezme místní server Tymy). Ověřeno 2026-11-04 s pracovním účtem,
  kterému organizace blokuje device code (`53003`).
- ❌ 2026-12-02: pracovní účet, `http://localhost:<port>/` → `AADSTS50011` („redirect URI …
  does not match the redirect URIs configured for the application '1fec8e78-…'“), dvakrát
  po sobě s různými porty. Seznam návratových adres patří aplikaci Microsoftu, Tymy ho
  nezmění. Výchozí přihlášení je proto kód zařízení, prohlížeč je druhá volba.
- `https://login.microsoftonline.com/common/oauth2/nativeclient` v systémovém prohlížeči
  **nefunguje** ✅: Microsoft adresu s kódem hned přesměruje na `/common/wrongplace`
  („Toto není správná stránka“) a kód se ztratí. Funguje jen ve vestavěném prohlížeči,
  který navigaci zachytí. Jiná (ne-localhost) adresa: Tymy nabídne pole pro vložení adresy.
- Microsoft návratové adresy u `/organizations` i u konkrétního tenantu kontroluje až po
  přihlášení (vymyšlená adresa neskončí chybou `AADSTS50011` hned).
- Politika vyžadující spravované zařízení (`53003` se stavem zařízení „Unregistered“ i v
  prohlížeči) neprojde ani tak.

### Systémový broker (microsoft-identity-broker) ✅ přihlášení ověřeno
Organizace s podmíněným přístupem vyžadujícím registrované zařízení (`53003`, stav
„Unregistered“, ověřeno 2026-12-02 u školního účtu) pustí jen tokeny vydané pro
registrované zařízení. Oficiální cesta na Linuxu je **microsoft-identity-broker**
(packages.microsoft.com; instaluje ho i Edge / `intune-portal`): zařízení zaregistruje
u Entra ID (workplace join), drží jeho PRT a tokeny vydává aplikacím přes D-Bus.

- D-Bus relace: služba `com.microsoft.identity.broker1`, objekt
  `/com/microsoft/identity/broker1`, rozhraní `com.microsoft.identity.Broker1`.
- Metody `getAccounts`, `acquireTokenInteractively`, `acquireTokenSilently`: vstup tři
  řetězce (`"0.0"`, correlation id, JSON požadavek), výstup JSON řetězec. ✅ Podpisy `sss → s`
  ověřeny introspekcí (microsoft-identity-broker 3.0.2, intune-portal 1.2610.8, Mint 22.3,
  2026-12-02); dále `acquirePrtSsoCookie`, `cancelInteractiveFlow`, `getLinuxBrokerVersion`.
  Služba je jen *activatable* (spustí ji první volání), na systémové sběrnici je ještě
  `com.microsoft.identity.devicebroker1`. `getAccounts` s `{clientId, redirectUri}` ✅
  odpovídá `{"accounts": []}` (před přihlášením přes broker).
- Požadavek `{"authParameters": {authority, clientId, redirectUri, requestedScopes,
  username?, account?, prompt?, additionalQueryParametersForAuthorization}}`, odpověď
  `{"brokerTokenResponse": {accessToken, idToken, expiresOn, account}}` nebo `{"error": …}`.
  Tvar podle reimplementace Himmelblau a MSAL. ✅ Ověřeno naživo 2026-12-02 (školní účet,
  `53003` u kódu): `acquireTokenInteractively` s autoritou tenantu vrátil token
  `aud=https://api.spaces.skype.com`; zařízení bylo předtím zaregistrované v Microsoft Intune.
- `acquireTokenSilently` vyžaduje v `authParameters` pole `authorizationType`: bez něj
  chyba „BrokerCore::GetTokenSilently called with invalid type: 0“; přijme 1, 3, 4,
  odmítne 2, 5–10. Používáme 1 ✅ (tiše token pro Teams i `https://graph.microsoft.com`).
  Chyba přichází uvnitř `brokerTokenResponse`: `{"error": {"context", "errorCode",
  "status", "subStatus", "tag"}}`.
- Broker nevrací refresh token: další tokeny (Graph, Outlook…) i obnova jdou přes
  `acquireTokenSilently` s účtem z odpovědi.
- ✅ Přihlášení z okna Tymy („Přihlásit přes Microsoft Intune“) ověřeno uživatelem
  2026-12-02 se školním účtem (chaty se načetly).
- Tymy: v klíčence se místo refresh tokenu uloží `broker:` + JSON účtu od brokeru
  (žádné tajemství), autorita účtu = tenant; tokeny pro skypetoken i Graph se berou tiše.
- Kód: `crates/api/src/auth/broker.rs`; ladění `tymy-cli broker [--login] [--silent
  [--scope S]] [--tenant T]`.

## 2. Výměna za skypetoken

- Pracovní: `POST https://authsvc.teams.microsoft.com/v1.0/authz`, `Authorization: Bearer <access token>`, prázdné tělo ✅
  - Odpověď: `tokens.skypeToken`, `tokens.expiresIn`, `regionGtms.chatService` (např. `https://emea.ng.msg.teams.microsoft.com`) ✅
- Osobní: `POST https://teams.live.com/api/auth/v1.0/authz/consumer` ❓
- Parser (`auth/skype.rs`) je záměrně tolerantní: token i expiraci hledá podle názvu klíče kdekoli v odpovědi.

## 3. Chat služba (chatsvc)

Hlavička `Authentication: skypetoken=<token>`. Id konverzací se v cestě kódují jako segment.

| Operace | Požadavek | Stav |
|---|---|---|
| Seznam konverzací | `GET /v1/users/ME/conversations?view=msnp24Equivalent&pageSize=200` | ✅ |
| Historie | `GET /v1/users/ME/conversations/{id}/messages?view=msnp24Equivalent\|supportsMessageProperties&pageSize=50&startTime=1`; starší stránky přes `_metadata.backwardLink` | ✅ |
| Odeslání | `POST /v1/users/ME/conversations/{id}/messages`, tělo `{content, messagetype: "RichText/Html", contenttype: "text", clientmessageid, imdisplayname}` | ✅ |

Formát zprávy: `id` (ms timestamp), `clientmessageid`, `content` (HTML), `messagetype`
(`RichText/Html`, `Text`, `ThreadActivity/*`, `Event/*`, `Control/Typing`, …),
`from` (URL končící MRI odesílatele), `imdisplayname`, `composetime`,
`originalarrivaltime`, `properties` (`edittime`, `deletetime`, `files` jako JSON řetězec,
`emotions` = reakce).

| Operace | Požadavek | Stav |
|---|---|---|
| Historie po 200 | `pageSize=200` funguje (víc server odmítne); i v `backwardLink` | ✅ |
| Seznam konverzací po stránkách | `_metadata: {backwardLink, forwardLink, syncState, totalCount}`; `backwardLink` míří na `/v1/users/8:orgid:<oid>/conversations?…&syncState=…` a vede na starší konverzace, poslední stránka ho nemá (ověřeno po 10: 4 stránky = všech 39) | ✅ |
| Reakce přidat | `PUT …/messages/{id}/properties?name=emotions`, tělo `{"emotions":{"key":"like","value":<ms>}}` | ✅ (uživatel 2026-11-05) |
| Reakce odebrat | `DELETE …/messages/{id}/properties?name=emotions`, tělo `{"emotions":{"key":"like"}}` | ✅ (uživatel 2026-11-05) |
| Úprava | `PUT …/messages/{id}`, tělo `{id, type:"Message", conversationid, content, messagetype, contenttype, imdisplayname}` | ✅ (uživatel 2026-11-05) |
| Smazání | `DELETE …/messages/{id}?behavior=softDelete` | ✅ (uživatel 2026-11-05) |
| Přečteno | `PUT …/conversations/{id}/properties?name=consumptionhorizon`, tělo `{"consumptionhorizon":"<id zprávy>;<čas ms>;<clientmessageid>"}` (formát jako v seznamu konverzací) | ✅ (uživatel 2026-11-05) |

Přečtení Tymy hlásí jen pro otevřený chat, když má okno fokus a není skryté; jednou pro
každou novou zprávu (i po chybě až s další zprávou).

### Zmínky při odesílání 🟡

Obsah: `<span itemtype="http://schema.skype.com/Mention" itemscope="" itemid="0">Jan Novák</span>`
(bez „@“), `itemid` = pořadí zmínky ve zprávě. V těle zprávy `"properties": {"mentions":
"[{\"@type\":\"http://schema.skype.com/Mention\",\"itemid\":0,\"mri\":\"8:orgid:<oid>\",
\"mentionType\":\"person\",\"displayName\":\"Jan Novák\"}]"}` (seznam jako JSON řetězec).
Tvar podle přijatých zpráv a známých klientů; odeslání čeká na ověření (2026-11-09).

### Obsah zpráv (HTML) ✅
- Zmínka v přijaté zprávě: `<span itemtype="http://schema.skype.com/Mention" itemid="N">`
  v HTML, osoba v `properties.mentions` (JSON řetězec s polem `{itemid, mri, mentionType,
  displayName}`). Web klient dělí celé jméno na zmínku po slovech (víc `itemid`, stejné
  `mri`). `mentionType` `person` = osoba; kanál, tým a štítek mají jiný typ.

Ověřeno na ~1200 reálných zprávách (struktura značek, bez obsahu):

| Prvek | HTML |
|---|---|
| Odstavec, prázdný řádek | `<p>…</p>`, `<p>&nbsp;</p>`; mezi bloky bývá `\r\n` (nevýznamné) |
| Formátování | `<strong>`/`<b>`, `<i>`, `<u>`, `<s>`, `<code>`, `<h1>`–`<h3>`, `<ul>/<ol>/<li>`, `<hr>`, `<table>` |
| Odkaz | `<a href=… rel="noreferrer noopener" target="_blank" title=…>`; soubory `itemtype="filesHyperlink"` nebo `…/HyperLink/Files` |
| Zmínka | `<span itemtype="http://schema.skype.com/Mention" itemscope itemid="0">Jméno</span>`; `itemid` = index do `properties.mentions` (`mri`, `mentionType` person/channel, `displayName`) |
| Emoji | `<span class="animated-emoticon-20-smile" type="(smile)"><img itemtype="http://schema.skype.com/Emoji" alt="🙂" …></span>` |
| Blok kódu | `<p itemtype="http://schema.skype.com/CodeBlockEditor">` (popisek, nezobrazovat) a `<pre class="language-php …"><code>` s `<span class="hljs-…">` a `<br>` |
| Odpověď | `<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="{id zprávy}"><strong itemprop="mri" itemid="{MRI autora}">Jméno</strong><span itemprop="time" itemid="{id}"></span><p itemprop="preview">zkrácený text</p></blockquote>` a za ním vlastní text; případně `<span itemprop="emojis">` |
| Přeposlání | `<blockquote itemtype="http://schema.skype.com/Forward">…</blockquote>` |

Odeslání odpovědi: tentýž `blockquote` před `<p>` s textem (náhled max. 150 znaků).
**Neověřeno** proti produkci, zda server nevyžaduje ještě něco v `properties`.

## 4. Real-time

Implementováno, ale **nefunguje** (❌, ověřeno 2026-11-04): long-poll zděděný ze Skype protokolu.
`POST /v1/users/ME/endpoints` vrací `410 Gone`, Microsoft ho vypnul. Okno proto zatím
obnovuje seznam konverzací každých 5 s. Původní postup:
1. `POST /v1/users/ME/endpoints` `{endpointFeatures}` → hlavička `Set-RegistrationToken`
2. `POST /v1/users/ME/endpoints/SELF/subscriptions` `{channelType: "httpLongPoll", template: "raw", interestedResources}`
3. opakovaně `POST /v1/users/ME/endpoints/SELF/subscriptions/0/poll` → `{eventMessages: [{resourceType, resourceLink, resource}]}`

Současný web klient používá WebSocket **trouter** (`*.trouter.teams.microsoft.com`).
Pokud long-poll nebude fungovat, je trouter další krok (stejně ho budeme potřebovat
pro příchozí hovory ve fázi 2).

### Trouter 🟡 (HAR 2026-11-11; spojení a přítomnost implementovány a ověřeny naživo)

Stav implementace (`crates/api/src/realtime/trouter.rs`, 2026-11-11): připojení, přihlášení,
ping, potvrzování doručených požadavků a odběr přítomnosti fungují proti produkci.
Registrace pro oznámení o zprávách také (viz bod 4); registrace pro hovory zatím ne. Authz odpověď uvádí adresy i pro další
regiony (`regionGtms.calling_trouterUrl`, `presenceUPS`, `calling_registrarUrl`); zatím
používáme pevnou `wss://go-eu…/v4/c` (jde přepsat v `endpoints.toml` → `trouter_url`).

Web klient drží **dvě** spojení: jedno pro chat a přítomnost (`ua: TeamsCDL`, registrace
`TeamsCDLWebWorker`), druhé pro hovory (`ua: SkypeSpaces`, registrace `SkypeSpacesWeb`).
Každé má vlastní `epid` (náhodné UUID koncového bodu).

1. Volitelně `GET https://go-eu.trouter.teams.microsoft.com/?check=<ms>&cor_id=<uuid>&epid=<uuid>&tc=<json>`
   → `200 "Trouter"` (kontrola dostupnosti).
2. WebSocket `wss://go-eu.trouter.teams.microsoft.com/v4/c?tc=<json>&timeout=40&epid=<uuid>&ccid=&cor_id=<uuid>&con_num=<ms>_<n>`,
   `tc = {"cv":"<verze trouter klienta>","ua":"TeamsCDL","hr":"","v":"<verze klienta>"}`,
   `Origin: https://teams.cloud.microsoft`. Při opětovném připojení jde klient rovnou na
   `reconnectUrl` a přidá `connectparams` z minula.
3. Rámce mají tvar socket.io 0.9 (`typ:id:endpoint:data`):
   - `1::` ← server: spojeno;
   - `5:::{"name":"user.authenticate","args":[{"headers":{"Authorization":"Bearer <token>","X-MS-Migration":"True"}}]}`
     → klient; token má `aud=https://ic3.teams.office.com`, `scp=Teams.AccessAsUser.All`;
   - `5:1::{"name":"trouter.connected","args":[{id, ccid, url, surl, curlb, healthUrl, reconnectUrl, registrarUrl, socketio, ttl, connectparams:{sr,sp,se,st,sig,…}}]}`
     ← server; `surl` (`https://<pub>-f.trouter…:3443/v4/f/<id>/`) je veřejná adresa klienta;
   - `5:N::{"name":"trouter.message_loss","args":[{droppedIndicators:[{tag,etag}]}]}` ← server,
     klient potvrdí `5:N+::{"name":"trouter.processed_message_loss",…}` (stejná data);
   - `5:N+::{"name":"ping"}` → `6:::N+["pong"]` (klient pinguje po každé zprávě a po ~15 s klidu);
   - `5:N+::{"name":"user.activity","args":[{state, cv}]}` → `6:::N+[]`;
   - `3:::{"id":<n>,"method":"POST","url":"/v4/f/<id>/<cesta>","headers":{…},"body":"<text>"}`
     ← server: doručený požadavek; klient odpoví
     `3:::{"id":<n>,"status":200,"headers":{"MS-CV":…,"trouter-request":<kopie>,"trouter-client":"{\"cd\":<ms>}"},"body":""}`.
     Hlavička `X-Microsoft-Skype-Content-Encoding: gzip` = tělo je gzip v base64.
4. Registrace adresy: `POST https://teams.cloud.microsoft/registrar/prod/V2/registrations` → 202
   ```json
   {"clientDescription": {"appId": "TeamsCDLWebWorker", "aesKey": "", "languageId": "en-US",
      "platform": "edge", "templateKey": "TeamsCDLWebWorker_2.7", "platformUIVersion": "<verze>"},
    "registrationId": "<epid>", "nodeId": "",
    "transports": {"TROUTER": [{"context": "", "path": "<surl>", "ttl": 3600}]}}
   ```
   (hovory: `appId: SkypeSpacesWeb`, `templateKey: SkypeSpacesWeb_2.6`, `platform: edgeChromium`).
   Autorizace: stačí hlavička `X-Skypetoken` (✅ ověřeno 2026-11-11, `202`). Registrace
   platí `ttl` sekund, Tymy ji obnovuje po 45 min. `trouter.connected` uvádí i novější
   `registrarUrl` (`communications.svc.cloud.microsoft/registrar/eu/v3/registrations`).
5. Přítomnost (✅ ověřeno): token `https://presence.teams.microsoft.com/.default`, povinné
   hlavičky `x-ms-client-user-agent` (`Teams-V2-Web`), `x-ms-correlation-id` (UUID),
   posíláme i `x-ms-endpoint-id` a `x-ms-client-version`; bez nich `400 Missing mandatory
   header`. Jednorázový dotaz: `POST /ups/emea/v1/presence/getpresence/`
   `[{"mri", "source": "ups"}]` → `[{mri, presence: {availability, activity, calendarData}, status}]`
   (stačí Bearer). Vlastní stav klient hlásí `PUT /ups/emea/v1/me/endpoints/`
   `{"id": "<epid>", "availability", "activity", "activityReporting": "Transport", "deviceType": "Web"}`
   → `201` poprvé, pak `200` (✅ ověřeno 2026-11-11; stejné povinné hlavičky jako odběr).
   Bez něj je uživatel pro ostatní Offline, pokud nemá otevřený jiný klient. `id` je stejné
   UUID jako `epid` trouteru. Tymy hlásí `Available`, po 5 min nečinnosti `Away`, a hlášení
   opakuje každých 60 s (při 120 s stav občas spadl na Offline, hlášení na serveru vyprší dřív).
   Ruční stav (✅ ověřeno 2026-11-11, bez HAR): `PUT /ups/emea/v1/me/forceavailability/`
   `{"availability": "Available|Busy|DoNotDisturb|BeRightBack|Away|Offline"}` → `200`;
   volitelně `"desiredExpirationTime": "<UTC ISO>"` (bez něj platí dny). V odpovědi
   `getpresence` je pak `presence.forcedAvailability: {availability, activity, expiry, publishTime}`
   (záznam zůstává i po vypršení, rozhoduje `expiry`). Zrušení server přímo neumí:
   `DELETE` i neznámé cesty vrací `401 {"substatuscode": 40102}`, prázdné tělo `400
   Availability is required`. Tymy proto ruční stav přepíše stavem `Available` s platností
   5 s; po vypršení platí zase stav z koncových bodů. Ladění: `tymy-cli presence --set dnd`,
   `--reset`, `tymy-cli ups <metoda> <cesta> [tělo]`.
   Odběr: `POST /ups/emea/v1/pubsub/subscriptions/<epid>`
   `{"trouterUri": "<surl>unifiedPresenceService", "shouldPurgePreviousSubscriptions": true,
   "subscriptionsToAdd": [{"mri": "8:orgid:…", "source": "ups"}], "subscriptionsToRemove": []}`.

Doručované cesty:
- `…/messaging`: tělo je stejná `EventMessage` jako u starého long-pollu
  (`{time, type: "EventMessage", resourceType: "NewMessage", resourceLink, resource: {…zpráva chatsvc…}}`),
  takže ji zpracuje stávající parser zpráv;
- `…/unifiedPresenceService`: `{"presence": [{mri, etag, source, presence: {availability, activity, deviceType, calendarData}}], "isSnapshot": bool}`;
- `…/callAgent/<uuid>/<náhodné>/conversation|call/<událost>/`: události hovoru, viz § 9.

### Reakce ✅

`properties.emotions` (pole, případně JSON řetězec s polem):

```json
[{"key": "like", "users": [{"mri": "8:orgid:<oid>", "time": 1793780837849, "value": "1793780837690"}]}]
```

Klíče: `like`, `heart`, `laugh`, `surprised`, `sad`, `angry` a nově kódy emoji ve tvaru
`<hex>[-<hex>]_<název>` (např. `1f44d_thumbsup`). Položky s prázdným `users` ignorujeme.
Další pozorované klíče `properties` (zatím nepoužité): `deltaEmotions`, `mentions`, `links`,
`qtdMsgs` (citované zprávy), `cards`, `pinned`, `originalMessageContext`.

Ladění: `tymy-cli raw "/v1/users/ME/conversations/<id>/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize=50&startTime=1"`.

## 5. Média ve zprávách (AMS)

Obrázky vložené do zprávy nejsou přílohy (`properties.files`), ale `<img>` značky
přímo v HTML obsahu zprávy:

```html
<img src="https://eu-api.asm.skype.com/v1/objects/0-weu-d5-<hex>/views/imgo"
     itemtype="http://schema.skype.com/AMSImage" itemscope="png"
     width="331.7" height="250" alt="obrázek" itemid="0-weu-d5-<hex>">
```

- Emoji mají `itemtype="http://schema.skype.com/Emoji"`, `src` na `statics.teams.cdn.office.net`
  a znak v `alt`. Zobrazujeme je jako text (`alt`), nestahují se.
- Stažení: `GET <src>` s hlavičkou `Authorization: skype_token <skypetoken>` ✅.
  Pozor, formát se liší od chatsvc (`Authentication: skypetoken=…`).
  Token posíláme jen na `https://*.asm.skype.com` (`crates/api/src/media.rs`).
- Varianty objektu (`/v1/objects/{id}/views/{view}`), ověřeno 2026-11-04:

  | View | Obsah |
  |---|---|
  | `imgo` | zmenšený JPEG náhled (např. 800×603); na něj odkazuje zpráva ✅ |
  | `imgpsh_fullsize` | originál (např. PNG 1088×820) ✅ |
  | `imgpsh_fullsize_anim` | originál, u GIFů s animací; používáme po kliknutí ✅ |
  | `original` | `400 Bad Request` ❌ |

- Nahrání obrázku (odeslání ze schránky) podle HAR web klienta (2026-11-05):
  1. `POST https://eu-prod.asyncgw.teams.microsoft.com/v1/objects/` (brána `asyncgw`, ne
     `eu-api.asm.skype.com`), hlavičky `x-ams-post-sharing-mode: Inline`,
     `x-ms-client-version: 1415/<verze>`, přihlášení v HAR chybí (export „sanitized“ odstranil
     `Authorization`), tělo `{"type": "pish/image", "permissions": {"<id chatu>": ["read"]},
     "sharingMode": "Inline", "filename": "…"}` → `201 {"id": "0-frca-d5-…"}`, `Location`;
  2. `PUT …/v1/objects/{id}/content/imgpsh`, `application/octet-stream` → `201`;
  3. zpráva `RichText/Html` s `<img src="https://eu-api.asm.skype.com/v1/objects/{id}/views/imgo"
     itemtype="http://schema.skype.com/AMSImage" itemscope="png" width height id itemid …>`
     (adresa na starém hostu) a v těle `"amsreferences": ["{id}"]`, v `properties` `blurHash`;
  4. web klient pak čte náhled z `…asyncgw…/v1/{oid uživatele}/objects/{id}/views/imgo?v=1`.
  Bez `x-ms-client-version` ❌ `400 {"title":"The 'User-Agent' header is missing or invalid.",
  "detail":"The platform id could not be created from the '…' value of 'User-Agent' header."}`
  na obou hostech, s `User-Agent` Tymy i Chrome (chyba mluví o User-Agent zavádějícím způsobem).
  S `x-ms-client-version: 1415/26101515216` (verze web klienta, souhlas uživatele 2026-11-05)
  a vlastním `User-Agent` ✅ `201`. Verze je v `endpoints.toml` → `media_client_version`.
  Ladění: `tymy-cli upload <chat> <soubor>` (nahraje, zprávu neodešle).
  Odeslání zprávy s obrázkem z okna ✅ ověřeno uživatelem (pracovní účet, 2026-11-05).
- „Píše…“ (odchozí): web klient posílá `POST …/messages` s `{"content": "", "contenttype":
  "Application/Message", "messagetype": "Control/Typing"}` → `201` ✅ (HAR 2026-11-05).
- Hlavičky web klienta k chat službě: `clientinfo: os=linux; …; clientName=skypeteams;
  clientVer=1415/…`, `behavioroverride: redirectAs404`, `x-ms-migration: True`; chat služba
  běží i přes proxy `https://teams.cloud.microsoft/api/chatsvc/emea/v1/…`.
- Metadata objektu: `GET /v1/objects/{id}` vrací JSON, např. `{"type": "pish/image",
  "filename": "MicrosoftTeams-image.png", …}` ✅.
- Ladění: `tymy-cli media <url> -o soubor`.

### Stav přečtení (read receipts) 🟡 implementováno, ověřit naživo (2026-12-09)
- `GET {chat služba}/v1/threads/{id}/consumptionhorizons` → `{id, version, consumptionhorizons:
  [{id: "8:…", consumptionhorizon: "<id zprávy>;<čas ms>;<clientmessageid>",
  messageVisibilityTime}]}` – záznam pro každého člena včetně mě.
- Ověřeno na vlastním chatu 1:1 (jen vztahy, žádné hodnoty): první číslo je id poslední přečtené
  zprávy (shoduje se s id zprávy v chatu), druhé čas přečtení ≥ prvnímu, třetí clientmessageid.
- Moje zpráva `n` je přečtená členem, když jeho první číslo ≥ `n`. Neukazuje se u kanálů a ve
  skupinách nad 20 členů (jako Teams).
- Trouter změny přečtení samostatně nehlásí (nemáme zmapované): dotaz při otevření chatu a pak
  každých 10 s, dokud moje poslední zpráva není přečtená všemi; nová zpráva od někoho jiného
  dotaz uspíší.

### Profilové fotky ✅ (2026-12-07)
- `GET /v1.0/users/{oid}/photos/96x96/$value` (Graph, token Graph), oid z MRI `8:orgid:<oid>`.
  404 = bez fotky (pak ještě `/photo/$value` – menší originál nemá velikost 96×96).
  403/400 (cizí tenant) = bez fotky. Ověřeno CLI `tymy-cli photo`: JPEG ~3 kB.
- V okně: fotky se chtějí při vykreslení, stahují se nejvýš po 6 (tik 500 ms) a ukládají do
  šifrované cache médií (`photo:<mri>`); bez fotky zůstanou iniciály.
- Obnova 1× týdně: záznam v cache = `TYF1` + čas uložení + bajty (prázdné = bez fotky, ať se
  server neptá při každém startu). Starší než 7 dní se ukáže a na pozadí stáhne znovu; po
  chybě sítě zůstane dosavadní a zkusí se za hodinu.

### Odeslání souboru (pracovní účet) 🟡 implementováno, ověřit naživo
Bez HAR, podle přijatých zpráv se soubory z OneDrive (vlastní historie, 2026-12-07) a Graph:
- Složka chatových souborů je lokalizovaná: v české OneDrive **„Soubory z chatu aplikace
  Microsoft Teams“** (29 souborů v historii), anglicky „Microsoft Teams Chat Files“. Hledá se
  mezi známými názvy ve `GET /v1.0/me/drive/root/children`, jinak se založí anglická.
- Nahrání: do 4 MiB `PUT /v1.0/me/drive/items/{složka}:/{název}:/content
  ?@microsoft.graph.conflictBehavior=rename`, větší `createUploadSession` a části po 10 MiB
  (`Content-Range`, bez tokenu, jen na `*.sharepoint.com`).
- Sdílení: `POST /v1.0/me/drive/items/{id}/createLink` `{type: view, scope: users,
  recipients: [{objectId}]}` pro členy vlákna (`8:orgid:<oid>` kromě mě). Členové z jiné
  organizace: NEOVĚŘENO (object id cizího tenantu může Graph odmítnout).
- Zpráva: `properties.files` = JSON řetězec s polem. Z přijatých zpráv: `id == itemid`
  (`sharepointIds.listItemUniqueId`), `objectUrl == fileInfo.fileUrl` (`webUrl`), `baseUrl ==
  fileInfo.siteUrl` (adresa OneDrive s `/` na konci), `fileInfo.shareUrl` = sdílecí odkaz
  (`https://<tenant>-my.sharepoint.com/:b:/g/…`, písmeno podle typu), `state: active`,
  `fileChicletState: {serviceName: teams, state: active}`, `@type:
  http://schema.skype.com/File`, `version: 2`. `permissionScope` bývá `organization`,
  `anonymous`, `Anyone` i prázdné; posíláme `users`.
- Průběh: části po 5 MiB (16 × 320 KiB), po každé se hlásí nahrané bajty; okno ukazuje
  „Nahrávám… N %“ za všechny soubory zprávy dohromady.
- Kód: `crates/api/src/upload.rs`, `TeamsBackend::upload_chat_file`; v okně 📎 (dialog přes
  xdg-desktop-portal `FileChooser.OpenFile`) nebo přetažení souborů do okna.

### Stažení přílohy (soubor na SharePointu) ✅ implementováno, ověřit naživo
- Příloha v `properties.files` odkazuje na SharePoint / OneDrive odesílatele (`shareUrl`,
  `objectUrl`). Bez prohlížeče ji stáhneme přes Graph: `GET /v1.0/shares/u!{base64url(URL)
  bez paddingu}/driveItem/content` s tokenem Graph (rozsah `Files.ReadWrite.All` v tokenu
  ověřen 2026-11-26).
- Graph odpoví `302` na podepsanou adresu `*.sharepoint.com/…download.aspx?…tempauth=…`;
  tu stahujeme **bez** tokenu a jen na hosty SharePointu / OneDrive (`crates/api/src/files.rs`).
- Přílohy mimo SharePoint (AMS) se stahují jako média se skypetokenem.

## 6. Middle tier (profily, hledání lidí)

Adresa z authz odpovědi: `regionGtms.middleTier` (např. `https://teams.microsoft.com/api/mt/emea`).
Autorizace: `Authorization: Bearer <access token pro skype_scope>` ✅ (stejný token, který se
vyměňuje za skypetoken); posíláme i `X-Skypetoken`. Ladění: `tymy-cli mt <METODA> <cesta> [json]`.

| Operace | Požadavek | Stav |
|---|---|---|
| Profily podle MRI | `POST beta/users/fetchShortProfile?isMailAddress=false&enableGuest=true&includeIBBarredUsers=true&skypeTeamsInfo=true`, tělo `["8:orgid:<oid>", …]` → `{value: [{mri, displayName, email, jobTitle, department, …}]}` | ✅ |
| Hledání v adresáři | `POST beta/users/searchV2?includeDLs=false&includeBots=false&enableGuest=true&source=newChat&skypeTeamsInfo=true`, tělo = JSON řetězec dotazu → `{value: [...], bestMatchSuggestions: [...]}` | ✅ |
| Hledání mimo organizaci | `GET beta/users/<email>/externalsearchv3?includeTFLUsers=true` → interně `userdiscovery.teams.microsoft.com/v4/discovery/…` | ❌ `400 BadRequest` (chybí hlavička/token, potřeba HAR) |
| Kalendář | `GET v2.1/me/calendars/default/calendarView?StartDate=2026-11-09T00:00:00.000Z&EndDate=…&shouldDecryptData=true` → `{count, value: [událost…]}` | ✅ 2026-11-09, oba pracovní účty |

Plánování schůzek (HAR web klienta 2026-11-09, vytvoření a zrušení schůzky; export
„sanitized“, tedy bez hlaviček `Authorization`): kalendář web klienta je vložený Outlook
(`x-owa-host-app: teams_desktop`, `x-owa-hosted-ux: true`).
1. `POST outlook.office.com/outlookgatewayb2/graphql` mutace `createOnlineMeeting`
   (`mailboxId` = e-mail, `calendarId` = id složky kalendáře, `providerType: TeamsForBusiness`,
   `providerAdditionalProperties: [{key: "meetingType", value: "Scheduled"}]`) → `joinUrl`
   a `providerProperties` (`links.options`, `links.update`, `links.shortJoinUrl`);
2. `POST outlook.office.com/owa/service.svc?action=CreateCalendarEvent&app=Calendar`
   (hlavička `action`), tělo `CreateItemJsonRequest:#Exchange` (`RequestServerVersion:
   V2018_01_08`, `TimeZoneContext` „Central Europe Standard Time“), položka
   `CalendarItem:#Exchange`: `Subject`, `Start`/`End` místní čas + `StartTimeZoneId`,
   `RequiredAttendees[].Mailbox{EmailAddress, Name, MailboxType, RoutingType: SMTP,
   AADObjectId}`, `IsOnlineMeeting`, `OnlineMeeting{joinUrl, providerProperties}`,
   `OnlineMeetingProvider: TeamsForBusiness`, `ExtendedProperty` (sada
   `00020329-0000-0000-C000-000000000046`, `SchedulingServiceUpdateUrl`,
   `SchedulingServiceMeetingOptionsUrl`), `ReminderMinutesBeforeStart: 15`,
   `ItemId`/`ClientSeriesId` = `localevent:<uuid>` → `Success`/`NoError`, `ItemId` události;
3. zrušení: `…/service.svc?action=CancelCalendarEvent`, tělo v hlavičce `x-owa-urlpostdata`
   (`CancelCalendarEventJsonRequest`: `EventId`, `EventScope: 1`) → `NoError`.

Tymy místo toho používá **Microsoft Graph** (zdokumentovaný, jedno volání): stejné
přihlášení (Teams desktop client id) dostane token pro `https://graph.microsoft.com/.default`
s `Calendars.ReadWrite` ✅ a pro `https://outlook.office.com/.default` s `Calendars.ReadWrite`,
`OWA.AccessAsUser.All` ✅ (2026-11-09, `tymy-cli token <scope>` vypíše jen nároky). Id událostí
z middle tieru (`objectId`) Graph zná přímo ✅ (`tymy-cli calendar --check-graph`, jen čtení).
- vytvoření: `POST /v1.0/me/events` `{subject, start/end {dateTime, timeZone: UTC}, attendees
  [{type: required, emailAddress}], isOnlineMeeting: true, onlineMeetingProvider:
  teamsForBusiness, isReminderOn, reminderMinutesBeforeStart, body, location}`;
- zrušení (organizátor): `POST /v1.0/me/events/{id}/cancel` `{comment}`;
- odpověď: `POST /v1.0/me/events/{id}/accept|tentativelyAccept|decline` `{sendResponse: true}`.
Zápis zatím neověřen (čeká na souhlas/test uživatele). Ladění: `tymy-cli graph <cesta>` (jen GET,
vypíše tvar odpovědi bez hodnot).

Kalendář (`tymy-cli calendar`): opakované schůzky přijdou jako jednotlivé výskyty
(`eventType: Occurrence`, `seriesMasterId`), časy `startTime`/`endTime` v UTC s posunem
(`2026-11-09T09:00:00+00:00`), `eventTimeZone` je název pásma Windows. Použitá pole:
`objectId` (id výskytu), `subject`, `isAllDayEvent` (začátek/konec = půlnoci v pásmu události),
`location`, `organizerName`, `bodyPreview`, `isCancelled`, `isOrganizer`, `myResponseType`
(`Accepted`, `NotResponded`, …), `showAs` (`Busy`, `Tentative`, …), `skypeTeamsMeetingUrl`
(odkaz „Připojit“), `skypeTeamsDataObject.cid` (chat schůzky `19:meeting_…@thread.v2`).
Odpověď **neobsahuje** čas připomenutí (`reminderMinutesBeforeStart` čteme, pokud by přišel);
výchozí je proto z `settings.toml`. Další pole: `iCalUID`, `cleanGlobalObjectId`,
`isPrivate`, `isResponseRequested`, `hasAttachments`, `categories`, `lastModifiedTime`.

## 7. Týmy a kanály ✅

Prázdné konverzace (ještě bez jediné zprávy) mají v `properties` `isemptyconversation: "True"`
a žádnou `lastMessage`: chaty naplánovaných schůzek, 1:1 s aplikací (`28:…`), nové kanály.
Web klient je v seznamu chatů neukazuje; Tymy také ne (kromě rozepsaného nového chatu
a otevřeného chatu), kanály ano (2026-11-09).

Kanály jsou v seznamu konverzací (`@thread.tacv2`). `threadProperties`:
- kořen týmu (zároveň obecný kanál): `threadType: "space"`, `productThreadType: "TeamsTeam"`,
  `spaceThreadTopic` = název týmu, `groupId`,
- kanál: `threadType: "topic"`, `productThreadType: "TeamsStandardChannel"`, `topic` = název kanálu,
  `spaceId` = id kořenového vlákna týmu, `groupId`.
- `lastjoinat` / `lastleaveat` (ms, text nebo číslo) ✅: u opuštěných týmů je odchod pozdější
  než připojení. Taková vlákna seznam konverzací vrací dál, oficiální klient je nezobrazuje
  a zprávy často končí `403` s `{"errorCode":209, "subCode":"AclCheckFailed", "details":
  "The initiator … is not a member of the roster …"}`. Tymy je ze seznamu vynechává
  (skupinové chaty ne); na `403` u jiných konverzací je skryje za běhu.
- `isdeleted: true` (bool) a `deleteTime` ✅ (2026-11-05): smazaný (zrušený) tým. Seznam
  konverzací ho vrací dál, historie odpoví `404` `{"subCode":"ThreadNotFound", "details":
  "Thread was not found as it is hard-deleted."}`. Tymy ho vynechává, i s kanály, jejichž
  `spaceId` míří na smazaný tým (samy příznak nemají).

## 8. Nový 1:1 chat

- Id 1:1 chatu: `19:<oid1>_<oid2>@unq.gbl.spaces`, object id seřazená vzestupně (pozorováno na všech
  existujících chatech) ✅.
- Dokud chat neexistuje, `GET …/conversations/<id>/messages` vrací `404` se `subCode: LocationLookupFailed` ✅.
- Založení: zkusíme odeslat zprávu na odvozené id; při 404 `POST /v1/threads`
  `{members: [{id, role: "Admin"}…], properties: {threadType: "chat", fixedRoster: "true", uniquerosterthread: "true"}}`,
  id z hlavičky `Location` ✅ (uživatel 2026-11-05).
- Skupinový chat: stejné `POST /v1/threads` se všemi členy, `fixedRoster: "false"`,
  `uniquerosterthread: "false"` a volitelně `topic` v `properties` ✅ (uživatel 2026-11-05). Tymy ho
  zakládá až s první zprávou, do té doby je jen v okně (dočasné id `draft:group:<n>`).
- Správa skupinového chatu (2026-11-09, neověřeno, bez HAR): přejmenování
  `PUT /v1/threads/{id}/properties?name=topic` `{"topic": "…"}`, přidání člena
  `PUT /v1/threads/{id}/members/{mri}` `{"role": "Admin"}`, odebrání a opuštění (vlastní MRI)
  `DELETE /v1/threads/{id}/members/{mri}`.
- Členové chatu: `GET /v1/threads/{id}?view=msnp24Equivalent` → `{id, members: [{id: "8:orgid:…",
  role, …}], properties, …}` ✅ (2026-11-04, skupinový chat, 12 členů).
- Jména pro seznam chatů bez názvu: 1:1 = druhé object id přímo z id chatu, skupina = členové
  vlákna; obojí pak `fetchShortProfile` (viz 6.). Pro lidi z jiných organizací vrací
  `fetchShortProfile` prázdné `value` ✅; pak záloha z odesílatelů v historii.

## 9. Hovory (signalizace) 🔬

Zdroj: HAR testovacího hovoru z web klienta (2026-11-10, „Uskutečnit testovací hovor“, echo bot).
Záznam byl pořízen bez obnovení stránky a jako „sanitized“, takže v něm **chybí WebSocket
trouteru** (0 rámců) a tokeny (nevíme, jaký `aud` flightproxy chce).

Všechna volání jdou přes **flightproxy** (`api[-emea].flightproxy.teams.microsoft.com/api/v2/…`),
které předává požadavky interním službám Skype (`conv`, `cc`, `broker`):

| Krok | Volání | Poznámka |
|---|---|---|
| založení | `POST api-emea.flightproxy…/api/v2/epconv` → 201 | tělo ~40 KB, viz níže; odpověď: `conversationController`, `links` (leave, addParticipant, mute, unmute, subscribe, …), `state` |
| odběr událostí | `GET …/ep/broker-…/api/v1/subscribe/{uuid}/0` | long-poll po 30 s (`nextSubscribeUrl`, `expirationTimeInSec`), hlavička `x-usebatching: 1`; v záznamu prázdný |
| pozvání protistrany | `POST …/conv/{id}/add` → 202 | `participants.from` (já: `8:orgid:…`, `endpointId`, `participantId`, `languageId`), `to` (MRI protistrany), `groupChat.threadId` (1:1 chat), `links.addParticipantSuccess/Failure` |
| metadata | `PUT …/conv/{id}/updateEndpointMetadata` → 200 | odpověď obsahuje `activeModalities.call.links.participants` (call hub `cc`) |
| parametry médií | `POST …/cc/v1/mcProxy/…/applyChannelParameters` → 202 | limity videa (rozlišení, fps, počet streamů) |
| zavěšení | `POST …/conv/{id}/leave` → 204 | `conversationTransactionEnd`, `callTransactionEnd` (`CallEndReasonLocalUserInitiated`) |

Hlavičky: `x-microsoft-skype-client: SkypeSpaces/1415/<verze>/os=linux; …`,
`x-microsoft-skype-chain-id` (UUID na celý hovor), `x-microsoft-skype-message-id` (UUID na
požadavek), `ms-teams-region/partition/ring`, `x-ms-migration: True`.

Tělo `epconv`:
- `conversationRequest`: `roster.rosterUpdate` a `links.*` (conversationEnd, conversationUpdate,
  localParticipantUpdate, addParticipantSuccess/Failure, addModalitySuccess/Failure,
  confirmUnmute, receiveMessage) jsou **URL na trouter klienta**
  (`https://pub-ent-….trouter.teams.microsoft.com:3443/v4/f/{trouter id}/callAgent/{uuid}/{náhodné}/…`).
  Server na ně posílá události, klient je dostane WebSocketem trouteru.
- `scenario: "UserInitiatedTestCall"` u testovacího hovoru.
- `participants.from`, `endpointCapabilities`, `clientEndpointCapabilities`, `endpointState`.
- `callInvitation.callModalities` (3 modality), `callInvitation.links` (progress,
  **mediaAnswer**, acceptance, redirection, end: opět trouter URL) a
  `callInvitation.mediaContent`:
  - `contentType: application/sdp-ngc-1.0`, `blob` = **SDP nabídka** (~34 KB),
    `mediaDescriptions`, `applyChannelParameters`, `mediaLegId`.

SDP nabídka je WebRTC s rozšířeními Microsoftu: `a=group:BUNDLE` přes 13 m-řádků
(1× audio `main-audio`, 11× video `main-video`/`applicationsharing-video`, 1× `m=x-data`
přes SCTP), `RTP/SAVP` s `a=fingerprint` + `a=setup:actpass` (DTLS-SRTP), `a=ice-options:trickle`,
`a=rtcp-mux`, vlastní `a=x-ssrc-range`, `a=x-signaling-fb`. Kodeky: opus, G722, PCMU/PCMA,
RED, CN, telephone-event; video H264, AV1, rtx. V nabídce je jediný host kandidát (trickle),
další kandidáti ani konfigurace relay (TURN) v HTTP provozu nejsou.

Zjištění:
- I 1:1 (testovací) hovor je na serveru **ad hoc schůzka** (`conversationType: adHocMeeting`,
  `isMultiParty`, `isHostless`): média jdou na mediální server Microsoftu (`cc`, `mcProxy`),
  ne přímo mezi klienty.
- Odpověď protistrany (SDP `mediaAnswer`), průběh a konec hovoru chodí **přes trouter**.
  Bez trouteru tedy nejde ani odchozí hovor, nejen příchozí.
- Klient používá upravené WebRTC ve web workeru (`precompiled-webrtc-web-worker`) a WASM
  zpracování zvuku (`wasmvqe`).

Druhý záznam (2026-11-11, s trouterem) doplnil průběh na straně serveru. Události chodí
na trouter adresy z `epconv` (těla gzip + base64):

| Čas | Událost | Obsah |
|---|---|---|
| +0,7 s | `conversation/conversationUpdate` (opakovaně) | stav konverzace a `links` (stejné jako odpověď `epconv`) |
| +1,0 s | `call/acceptance` | `callAcceptance.links` (callLeg, mediaRenegotiation, hold, updateCallState, applyChannelParameters, …), `callKeepAliveInterval` a **`mediaContent.blob` = SDP odpověď** |
| | odpověď klienta na `acceptance` | `200` s tělem `callAcceptanceAcknowledgement.links` (mediaRenegotiation, transfer, replacement, controlVideoStreaming, updateMediaDescriptions: další trouter adresy) |
| +1,5 s | `conversation/rosterUpdate` (opakovaně) | `participants.<mri>` (`state`, `details`, `endpoints.<id>.call.mediaStreams[]`), `participantCounts` |
| +3,6 s | `conversation/addParticipantSuccess` | `participants`, `participantInfos[]` (echo bot připojen) |
| konec | `call/end` | `callEnd` (`reason`, `phrase`, `sender`); klient už hovor nezná → `404` |

SDP odpověď mediálního serveru: stejných 13 m-řádků, `a=setup:passive` (DTLS klient jsme my),
vlastní `ice-ufrag/pwd` a `fingerprint` na každém řádku, **4 relay kandidáti** (2× UDP,
2× `tcp-pass`, port 3478) a rozšíření `x-source-streamid`, `x-mediabw`, `x-plaza-msi-range`.
Samostatná událost `mediaAnswer` u testovacího hovoru nepřišla, odpověď je v `acceptance`.

Přihlašovací údaje k relay (TURN): `GET https://teams.microsoft.com/trap/tokens`
(`api-version: 2`) → `{"tokens": [{"realm": "\"rtcmedia\"", "username", "password"}], "expires": 604800}`.
Po spojení přijde do chatu zpráva `messagetype: Event/Call` (`properties.s2spartnername: concore_gvc`).

**Zkouška signalizace (✅ 2026-11-11, `tymy-cli call-probe`, `crates/api/src/calls.rs`):**
testovací hovor s echo botem bez médií proti produkci.
- Autorizace flightproxy (`epconv`, `add`, `leave`): stačí hlavička `X-Skypetoken`
  (+ `x-microsoft-skype-chain-id`, `-message-id`, `-client`). Adresa služby je v authz
  odpovědi (`regionGtms.calling_conversationServiceUrl`).
- Stačí zkrácené tělo `epconv` (viz `conversation_body`) a nabídka SDP jen se zvukem
  (jeden m-řádek, `callModalities: ["Audio"]`): `201`, konverzace `adHocMeeting`,
  `add` echo bota `202`, do ~1 s `call/acceptance` s odpovědí SDP (32 řádků, 1× audio,
  4 relay kandidáti, `setup:passive`), `leave` `204`.
- Nabídka s portem 9 a adresou `0.0.0.0` = „vypnutá média“: server hovor ukončí
  (`call/end` 410 `DisabledMediaNotSupported`) a `add` pak vrátí `404` (subCode 5152).
  Náhodné ICE údaje a otisk certifikátu serveru nevadí, dokud se média nenavazují.
- Otevřené: `call/acceptance` přijde dvakrát (server nejspíš nepovažuje potvrzení
  `callAcceptanceAcknowledgement` za doručené) a bez navázaných médií nepřijdou
  `rosterUpdate` ani `addParticipantSuccess`.

**Příchozí hovor (🔬 HAR 2026-11-20, 1:1 hovor od kolegy, přijat, ~40 min, zavěsil volající):**
- Oznámení **nechodí** přes registraci `TeamsCDLWebWorker`. Web klient má **druhé trouter
  spojení** (`tc.ua: "SkypeSpaces"`, navíc parametr `dom=teams.cloud.microsoft`) a pro jeho
  `surl` druhou registraci v registraru: `appId: SkypeSpacesWeb`,
  `templateKey: SkypeSpacesWeb_2.6`, `platform: edgeChromium`, jinak stejné tělo i TTL 3600.
- Doručení: `POST <surl>` (bez podcesty, `user-agent: Skype-NotificationHub`,
  `content-type: text/xml`, ale tělo je JSON), `{"evt": 107, "gp": "<base64 JSON>"}`.
  `gp` obsahuje:
  - `callNotification.from` / `.to`: `id` (MRI), `displayName`, `endpointId`, `participantId`,
    `tenantId`;
  - `callNotification.links`: `attach`, `progress`, `reject` (flightproxy URL),
    `mediaAnswer: cc://ma`, `udpTransport`;
  - `callNotification.mediaContent`: SDP nabídka (`application/sdp-ngc-0.5`) s `mediaLegId`;
  - `conversationInvitation.conversationController`, `isMultiParty`;
  - `debugContent.callId` (= `x-microsoft-skype-chain-id` celého hovoru), `callStartTime`.
- Průběh na straně volaného (vše `POST` přes flightproxy se `X-Skypetoken` a hlavičkami
  `x-microsoft-skype-chain-id/-message-id/-client`):

| čas | požadavek | tělo → odpověď |
|---|---|---|
| 0 s | `links.attach` (`…/cc/v1/forked/…/attach`) | `attach.links.end` + `additionalActions[0]` (připojení ke konverzaci: `roster.rosterUpdate`, `links.conversationEnd/…`, `participants.from`), callbacky = trouter `<surl>callAgent/<uuid>/<tag>/…` → `200`, `callInvitation.links` (`progress`, `acceptance`, `mediaAnswer`, `redirection`, `newOffer`, `callLeg`, `subscribe`), `callModalities`, roster a `links` konverzace (`leave`, `mute`, …) |
| +0,6 s | `callInvitation.links.progress` | `{"callProgress": {"sender", "status": "ringing", "phrase": "ringing"}}` → `202` (protistrana slyší vyzvánění) |
| +0,6 s | broker `subscribe` (GET, každých 20 s) | `202` |
| +14 s | `callInvitation.links.acceptance` (`…/accept`) | `callAcceptance`: `acceptedBy`, `acceptedCallModalities: ["Audio"]`, `links` (trouter callbacky `mediaRenegotiation`, `transfer`, `replacement`, …), `mediaContent` = **SDP odpověď** (`application/sdp-ngc-1.0`, `mediaLegId` z oznámení) → `200` |
| +14 s | `conv/…/updateEndpointMetadata`, `updateParticipantProperties`, `negotiations/…/answer` | doplňkové; `answer` odpovídá na `call/mediaRenegotiation` z trouteru |
| konec | trouter `call/end` + `conversation/conversationEnd` | `callEnd.phrase: "LocalUserInitiated"` (zavěsil volající), `subCode 5002` |

- Odmítnutí se v záznamu nevyskytuje: odkaz `callNotification.links.reject` existuje, tvar
  těla neznáme. Bez přijetí oznámení vyprší (zvonění na ostatních zařízeních pokračuje).
- Přijetí vyžaduje SDP odpověď, tedy skutečná média; bez nich jde jen zvonění,
  `progress: ringing` a odmítnutí/ignorování.
- Odmítnutí (z JS web klienta `calling-pluginless`, `rejectIncomingCall`): `DELETE` na
  `callInvitation.links.callLeg` z odpovědi `attach` (před `attach` na
  `callNotification.links.reject`), tělo `{"callEnd": {"code": 603, "subCode": 0,
  "phrase": "LocalUserInitiated", "resultCategories": ["Success"]}}`.
- Tymy (2026-11-20): druhé spojení `SkypeSpaces` + registrace `SkypeSpacesWeb_2.6`
  (`crates/api/src/backend.rs` `keep_calls_link`), oznámení → `attach` bez médií
  (`requireMediaContent: false`, jen `links.end`) → `progress: ringing`; v okně lišta
  a notifikace, odmítnutí přes `callLeg`. Připojení a registrace ověřeny (202), zvonění
  zatím ne.

**Média (✅ 2026-11-20, `tymy-cli echo-call`, `crates/media`):** zvuk oběma směry
s echo botem přes produkci. Engine je GStreamer `webrtcbin` (ICE přes libnice, DTLS-SRTP,
Opus). Relay servery z `trap/tokens` jsou zadané jako `turn://` (UDP 3478 i TCP 443). Kandidáti jdou celí
v nabídce (bez trickle), výchozí adresa m-řádku je relay. Průběh hovoru s testovacím tónem:
spojení ICE a DTLS ~0,5 s po `call/acceptance`, 0–9 s hláška bota, ~12 s ticho (nahrává),
pak se vrací náš tón (−14 dB, odesláno −13 dB).

Co server vyžaduje od nabídky (jinak `call/end` s `SdpParsingError … Attribute badly
formatted` nebo `CannotSupportAnyMedia`), řeší `sdp::to_ms`:
- kandidáti jen UDP přes IPv4, protokol malými písmeny (IPv6 link-local a TCP `tcptype`
  odmítne; web klient píše TCP jako `tcp-act`);
- `a=rtpmap:<pt> opus/48000/2` (malými, s počtem kanálů) a `a=fmtp … useinbandfec=1`;
- bez `a=rtcp-mux-only`; `a=ssrc` + `a=x-ssrc-range` s pevným SSRC odesílače.

Odpověď serveru nemá atribut směru (`a=sendrecv`). `webrtcbin` ji pak odmítne zavádějící
chybou „Cannot intersect dtls setup attributes“, `sdp::from_ms` proto směr doplňuje.
Statistika přijatého proudu (`inbound-rtp`) se po hlášce bota přestane zvyšovat, i když zvuk
dál chodí (přehrávání má zřejmě jiný proud). Úspěch se proto měří hlasitostí (`level`).

Konec testovacího hovoru: echo bot neposílá `call/end`. Asi 50 s po spojení jen odejde:
přijde `conversation/rosterUpdate` (`type: Delta`), bot má v něm `state: inactive`
a `participantCounts.totalParticipants` klesne na 1. Klient by na schůzce zůstal sám.
Tymy proto u hovoru 1:1 zavěsí sám, když počet účastníků klesne na 1 poté, co už
byl aspoň 2. `call/acceptance` (a tím i `Connected`) navíc přijde dřív, než doběhne
`addParticipant`, tedy dřív, než volající zná id hovoru.

Hovor s člověkem (1:1): stejný postup jako s echo botem, jen `to` je MRI protistrany,
bez `scenario` a `groupChat.threadId` je id 1:1 chatu (`19:<oid1>_<oid2>@unq.gbl.spaces`,
seřazená). Když protistranu nejde přizvat, čeká se `conversation/addParticipantFailure`.
Její tělo zatím nemáme z odchytu. Tymy v ní hledá kód SIP (486 obsazeno, 603 odmítnuto,
480/408 nezvedá) a hovor ukončí.

Video (ověřeno s echo botem 2026-11-23): bot video odmítne, odpověď má
`m=video 0 RTP/AVP 107` jen s `a=label:main-video`, bez `a=mid`, ICE údajů a směru.
`webrtcbin` pak odmítne celou odpověď („media 1 is missing … 'mid'“, potom „… 'ice-ufrag'“),
proto `sdp::from_ms` doplní mid podle `a=group:BUNDLE` a ICE údaje a otisk z prvního média
a nastaví `a=inactive`. V relaci přišlo `a=x-plaza-msi-range:1-100 101-200` a u zvuku
`a=x-source-streamid:201`, což jsou identifikátory proudů (MSI) pro vyžádání obrazu.
`webrtcbin` u druhého média v BUNDLE píše port 0 a `a=bundle-only` a u H264 nepíše `a=fmtp`.
`sdp::to_ms` dává sdílený port a `packetization-mode=1;profile-level-id=42e01f;level-asymmetry-allowed=1`.

Vyžádání obrazu protistrany (z kódu web klienta, zatím neověřeno): klient pošle
`controlVideoStreaming` (`controlInfo: [{control: "start", sourceId, streamMsid, fmtParams}]`)
nebo `applyChannelParameters.multiChannelParameter` (`mids`, `mediaParameter` = JSON
s `controlVideoStreaming` typu `sr`) na odkaz `links.applyChannelParameters` /
`links.controlVideoStreaming` z odpovědí mediálního řadiče. Přednostně ale jde datovým kanálem
(`m=x-data`, SCTP).

Přizvání dalšího účastníka (neověřeno živě): stejné tělo jako pozvání protistrany
(`participants.from/to`, `links.addParticipantSuccess/Failure`) na `links.addParticipant`.
Odchozí hovor ho má v odpovědi na založení konverzace, přijatý v odpovědi `attach`
(`additionalActionResponses[0].output.links`: leave, addParticipant, removeParticipant,
addModality, mute, unmute, admit, getAllParticipants, …). U přijatého hovoru Tymy nezná
chat, a proto posílá `groupChat: null`.

Záznam hovoru v chatu: zprávy `messagetype: Event/Call`, ke každému hovoru dvě.
- `callStarted`: `<partlist alt ="">` bez účastníků.
- `callEnded`: `<ended/><partlist count="N">` s `<part identity="8:orgid:…"><name>`,
  `<displayName>` a `<duration>`.
  - `<duration>` je u všech stejná: je to délka celého hovoru, ne účasti jednotlivce
    (ověřeno na schůzce s 64 účastníky).
  - Jmen je v seznamu nejvýš 25, skutečný počet nese atribut `count`.
- Obě mají v `<meetingDetails>` hodnoty `callId`, `callEventType`,
  `conversationStartTime` (UTC, `MM/DD/YYYY HH:MM:SS`) a `meetingType` (`Adhoc` u hovoru,
  `Scheduled`/`Recurring` u schůzky).
- `startTime`/`endTime` v meetingDetails patří k naplánované schůzce (u hovoru
  `01/01/0001`).
- Konec přijde jako zpráva zhruba v čase konce hovoru.

Schůzka (např. naplánovaná `Scheduled`) má v chatu kromě `Event/Call` i zprávy
`RichText/Media_CallRecording` (stav nahrávání `Initial` → `ChunkFinished` → `Success`,
`RecordingContent`, `RecordingStorage`) a `RichText/Media_CallTranscript`. Tymy je zatím
nezobrazuje. Schůzky v `48:calllogs` nejsou.

Nahrávání (z kódu web klienta, neověřeno živě):
- Nahrává bot `28:bdd75849-e0a6-4cce-8fc1-d7c0d4da43e5` (Teams). Klient ho přizve
  `addParticipant` s `participantInvitationData.botData`: `meetingTitle`, `clientInfo`,
  `callId`, `threadId`, `recorderFeatures`, `mode`, `iCalUid`, `consumerType`,
  `spokenLanguage`, `correlationId` a `initiatorUserToken` (token spouštějícího).
- Příkazy start/stop jdou na `commandUrl` z `endpointMetadata` bota.
- Stav je v rosteru u bota:
  `endpoints…endpointMetadata.processingModes.recording.state` (`Active`, `Inactive`,
  `WaitingForMeetingLive`, `Paused`) a `userId`, tedy kdo nahrávání spustil.
- Další režimy bota: `realTimeTranscript`, `closedCaptions`, `copilot`.

Spuštění nahrávání (odchyt z web klienta 2026-11-23, schůzka „Sejít se hned“ jen se sebou):
1. **Token pro nahrávací službu:** obnovovacím tokenem (`grant_type=refresh_token`, client id
   web klienta) s `scope=4580fd1d-e5a3-4f56-9ad1-aab0e3bf8f76/.default openid profile
   offline_access`. Vrácený token má `scp=access_recorder_service`.
2. **Přizvání bota:** `POST <conv>/add` (stejný jako `addParticipant`), `to` je
   `28:bdd75849-…`, k tomu `participantInvitationData.botData`:
   - `meetingTitle` (prázdný), `clientInfo: "Teams-R4"`, `callId`, `threadId`;
   - `recorderFeatures`: `enablePPTSharing`, `intermediateLiveCaptions`,
     `actionItemsEnabled`, `enableEmailAndMeetingLanguageModel`, `ceoSummit`,
     `useUnmixedAudio`, `enableTranscriptMeetingChaptering`;
   - `mode: "RecordingAndTranscription"`, `iCalUid`, `consumerType: "Teams"`,
     `spokenLanguage`, `exchangeId`, `meetingOrganizer` (jméno);
   - **`initiatorUserToken`** = token z kroku 1.

   Odpověď je `202`, pak přijde trouterem `conversation/addParticipantSuccess` s
   `participantInfos` bota (endpointId, participantId).
3. **Příkaz start:** `POST https://api.flightproxy.teams.microsoft.com/api/v2/ep/
   <instance>.callrecorder.teams.cloud.microsoft:20088/v2/oncommand/<id>`, **bez
   Authorization** (oprávnění nese adresa) a s hlavičkami `requestid` a
   `x-microsoft-skype-chain-id`. Tělo:
   - `timestamp`, `participantMri` (já), `participantLegId` (moje participantId);
   - `action: "start"`, `processingModes: ["recording", "realTimeTranscript"]`;
   - `actionParameters`: `recordingFeatures` jako výše a `recordingStorageSettings:
     [{StorageType: "OnedriveForBusiness", StorageLocation: "Recordings", FileName}]`;
   - dál `correlationId`, `meetingTitle`, `meetingOrganizer`, `recordingMode: "Normal"`,
     `spokenLanguage`, `type: "start"` a `participantSkypeToken: ""`.

   Odpověď je `200 {"CorrelationId"}`.

Adresa `oncommand/<id>` v HTTP ani v trouteru nebyla. Klient ji bere z `commandUrl`
v `endpointMetadata` bota v rosteru, který u schůzky chodí jinou cestou (datový kanál nebo
broker), v obou záznamech chybí.

Zastavení (druhý odchyt 2026-11-23) je stejný `POST` na stejnou `oncommand/<id>` s tělem
`timestamp`, `participantMri`, `participantLegId`, `action: "stop"`,
`processingModes: ["recording", "realTimeTranscript"]`, `participantSkypeToken: ""`
(bez `actionParameters`). Odpověď je `200` se stejným `CorrelationId` jako u startu.
Instance nahrávací služby i port se liší hovor od hovoru (`…-p04-api…:20088`,
`…-p08-api…:23333`).

Historie hovorů: obyčejné hovory 1:1 (tlačítko Volat) se do chatu **nezapisují**.
Jsou jen v konverzaci `48:calllogs`:
- `GET /v1/users/ME/conversations/48%3Acalllogs/messages`;
- zprávy typu `Text` s obsahem „Call Logs for Call <id>“;
- `properties.call-log` je JSON řetězec s poli `startTime`, `connectTime` (null u nepřijatého),
  `endTime`, `callDirection` (`incoming`/`outgoing`), `callType` (`twoParty`, …),
  `callState` (`accepted`, …), `originator`, `target` (MRI),
  `originatorParticipant`/`targetParticipant` (`id`, `displayName`), `callId` a `threadId`
  (u 1:1 null).

## Jak odchytit provoz (HAR)

Záznam pořizuje uživatel v **Google Chrome** (Chromium, Edge): jen ty ukládají do HAR i rámce
WebSocketu (`_webSocketMessages`), Firefox je vynechává. HAR obsahuje tokeny a cookies, proto
**nikdy do repozitáře** (`*.har` je v `.gitignore`) a analyzuje se jen očištěná kopie.

1. Otevřít `https://teams.microsoft.com/v2/` a přihlásit se (osobní účet: `teams.live.com`).
2. F12 → **Network**: zapnout *Preserve log* a *Disable cache*, filtr nechat **All**
   (WS i Fetch/XHR). Ikonou ⊘ smazat dosavadní záznam.
3. Obnovit stránku (F5), aby se zachytilo připojení trouteru od začátku. Pak provést
   scénáře, mezi nimi pár sekund pauza:
   - **trouter:** nechat Teams 1–2 min v klidu; z jiného zařízení (mobil, Tymy s druhým
     účtem) poslat do chatu zprávu, začít psát („píše…“), přidat reakci; změnit vlastní stav
     (dostupný → nerušit → dostupný);
   - **obrázek:** do chatu vložit obrázek ze schránky (Ctrl+V) a odeslat (✅ zachyceno 2026-11-05, není třeba opakovat);
   - **soubor:** v chatu 📎 → nahrát malý soubor z počítače a odeslat; v kanálu totéž;
   - **hovor:** ⚙ Nastavení → Zařízení → *Uskutečnit testovací hovor* (echo bot, nikoho
     neruší), nechat ho doběhnout nebo po ~20 s zavěsit. Záznam musí začít obnovením
     stránky (F5), jinak v něm chybí trouter, přes který chodí odpověď a události hovoru;
   - **lidé mimo organizaci:** do hledání napsat celou e-mailovou adresu člověka z jiné
     organizace a otevřít s ním chat (nic neposílat);
   - ~~kalendář~~ hotovo: čtení přes middle tier, vytvoření/zrušení schůzky zachyceno
     (HAR 2026-11-09), zápis přes Graph.
4. Network → ⤓ → *Export HAR (with sensitive data)* → uložit **mimo repozitář**, např.
   `~/teams.har`. (Volbu je třeba povolit: DevTools ⚙ → Preferences → Network → *Allow to
   generate HAR with sensitive data*.) Očištěný HAR by vynechal hlavičky `Authorization`
   a cookies; my potřebujeme vědět, který token se kam posílá: skript z tokenu ponechá jen
   `aud`, `scp` a `appid`, zbytek včetně podpisu zahodí.
5. Očistit: `python3 -I tools/har-redact.py ~/teams.har` → `~/teams.redacted.har` + přehled
   volání a rámců trouteru. Skript odstraní tokeny (hlavičky, URL, těla, rámce WebSocketu),
   cookies, e-maily, texty zpráv a jména (`--keep-text` je ponechá) a binární obsah.
   Původní `~/teams.har` pak smazat.
6. Analyzuje se `~/teams.redacted.har`; zjištění se zapíšou sem, fixtury do
   `crates/api/tests/fixtures/` jen syntetické.

Zajímá nás hlavně:
- trouter: `GET …/v4/a` (nebo `/v3/a`) s parametry, odpověď (`socketio`, `surl`, `ccid`),
  registrace `POST https://teams.microsoft.com/registrar/prod/V2/registrations`, URL WebSocketu
  a sled rámců (handshake, autentizace, `ping`, příchozí `3:::{…}` a odpovědi na ně);
- obrázek: host a hlavičky nahrání (`POST …/v1/objects`, `User-Agent`, `x-ms-*`), tělo
  a následné `PUT` s obsahem;
- soubor: nahrání do OneDrive/SharePointu (hostitel, token pro koho), sdílení a tělo odeslané
  zprávy s `properties.files`;
- hledání mimo organizaci: hlavičky a token požadavku na `externalsearchv3` / `userdiscovery`.

Ladicí výstup Tymy: `tymy-cli -vv chats` vypíše těla odpovědí se zredigovanými tokeny.

## Otevřené body

- [x] Ověřit přihlášení, seznam chatů a historii pro pracovní účet (2026-11-04)
- [x] Ověřit odeslání zprávy (z okna, 2026-11-04)
- [ ] Zjistit skutečné hodnoty pro osobní účty (autorita, client id, scope, authz, chat host)
- [x] Ověřit long-poll: nefunguje (410 Gone)
- [ ] Implementovat trouter (WebSocket) pro okamžité doručování
- [x] Hlásit přečtení serveru (consumption horizon); ✅ (uživatel 2026-11-05)
- [x] Jména účastníků chatů bez nutnosti číst historii (profily z middle tier, 2026-11-04)
- [x] Authorization code + PKCE pro organizace s blokovaným device code (2026-11-04)
- [x] Stránkování seznamu konverzací (`_metadata.backwardLink`) pro účty s >200 chaty (2026-11-04)
- [x] Líné načítání starších stránek seznamu (kurzor `backwardLink` z předchozí části) (2026-11-05)
- [x] Zobrazení vložených obrázků (AMS náhled + originál)
- [x] Odesílání obrázků ze schránky (AMS přes `asyncgw`, `amsreferences`) (2026-11-05)
- [ ] Odesílání souborů: work = OneDrive „Microsoft Teams Chat Files“ + `properties.files`
  (OneDrive povolen jen pro odeslání souboru, 2026-11-09); personal = AMS
