# Kuvert

Ett e-postprogram för skrivbordet COSMIC, skrivet i Rust med libcosmic. Logga in
med Google eller med Hotmail/Outlook, och läs allt i en inkorg. Det hör ihop med
[LFS-bygget](https://github.com/felixarvid2/LFS) och dess AI-agent, men fungerar
utan agenten också. Kuvert följer skrivbordets färger och ljusa eller mörka
läge, och talar svenska eller engelska.

![Inkorgen med ett samtal öppet](docs/inkorgen.png)

**Innan du loggar in första gången** behövs ett klient-id hos Google och
Microsoft. Det är gratis och tar några minuter, se
[docs/inloggning.md](docs/inloggning.md).

## Vad som är lånat, och från vem

| Funktion | Förebild | Tangent |
|---|---|---|
| Alla konton i en inkorg, med en färg för varje | Thunderbird, Apple Mail, Mimestream | |
| Mejl från människor för sig, notiser och nyhetsbrev för sig | Gmail, Outlook, Superhuman | Ctrl+Tab |
| Ångra skickat, 5 till 30 sekunder | Gmail | Ctrl+Z |
| Skicka och arkivera samtalet på en gång | Gmail, Superhuman | Ctrl+Skift+Enter |
| Snooza, och skicka senare | Gmail, Spark | `b` |
| Allt i ett fält: kommandon, mappar och sökning | Superhuman | Ctrl+K |
| En bokstav räcker: `e` arkiverar, `r` svarar, `j` och `k` bläddrar | Gmail | F1 visar alla |
| Spårning stoppas, och spåraren nämns vid namn | HEY | |
| Bilder på nätet hämtas först när du säger till | Apple Mail, Thunderbird | |
| Första mejlet från en ny avsändare märks ut | HEY | |
| Avanmälan med ett tryck | Gmail, Apple Mail | |
| Alla prenumerationer på ett ställe, de du läser minst först | Gmail, Outlook | |
| Behåll bara det senaste brevet från en avsändare, så slängs de äldre av sig själva | Outlook | |
| Sök med `från:anna har:bilaga -utkast äldre:6m större:5M i:skickat`, eller tryck på förslagen under fältet | Gmail | Ctrl+L |
| Sök efter det som står inuti bilagor: PDF, Word, Excel, PowerPoint och LibreOffice | Gmail, Outlook | |
| Spara en sökning, så ligger den i sidofältet | Thunderbird, Apple Mail, Outlook | |
| En sökträff i ett långt samtal öppnas direkt, även om den ligger långt upp | Gmail | |
| Sök i samtalet som är öppet, och gå från träff till träff | Gmail, Apple Mail | Ctrl+F |
| Gör någon till favorit: mejlen är alltid viktiga, och du kan få aviseringar bara från favoriter | Apple Mail, Outlook | |
| Alla bilagor i en lista, med små bilder | Yahoo Mail, Spark | Ctrl+7 |
| Läs texten i en PDF eller ett Word-dokument här, utan att öppna filen | Gmail, Outlook | |
| Bilder visas direkt i mejlet, och stora i fönstret | Gmail, Apple Mail | |
| Tryck på en avsändare: era senaste samtal, filer och hur länge ni har skrivit | Outlook, Spark | |
| Ett mejl som ligger bifogat, eller en `.eml`-fil, öppnas här | Thunderbird, Outlook | |
| Sammanfatta, föreslå svar, skriv åt mig | Gmail, Superhuman, Spark | Ctrl+J |
| Svara på kallelser direkt i mejlet | Gmail, Outlook, Apple Mail | |
| Tysta ett samtal, blockera en avsändare | Gmail, Outlook | `m` |
| Lägg alltid mejl från en avsändare i en viss mapp, som skapas på stället | Gmail, Outlook, Thunderbird | `v` |
| Påminnelse om ingen svarar | Gmail, Superhuman, Spark | |
| Mallar för det du ofta skriver | Gmail, Outlook, Spark | |
| Grupper: spara mottagarna som *Familjen*, och skriv sedan bara namnet | Gmail, Outlook, Apple Mail | |
| Skicka ett gammalt mejl igen med ändringar, eller vidarebefordra ett som bilaga | Thunderbird, Outlook | |
| Vidarebefordrade mejl behåller tabeller, länkar och bilder. Bilder på nätet följer bara med om du har visat dem | Gmail, Outlook | |
| Tabeller och knappar ser ut som tabeller och knappar, i skrivbordets färger | Alla stora klienter | |
| Svara på bara det du har markerat i mejlet | Thunderbird, Apple Mail | |
| Skriv från fler av dina adresser, och svara från den mejlet kom till | Gmail, Outlook, Thunderbird | |
| Börja på ett utkast här och fortsätt på telefonen, eller tvärtom | Gmail, Apple Mail | |
| Läs ett annat mejl mitt i ett utkast. *Fortsätt skriva* tar dig tillbaka dit du var | Gmail, Outlook | |
| Stavningskontroll på flera språk samtidigt, som inget skickar från datorn | Thunderbird, Apple Mail | |
| Fetstil, listor och länkar syns medan du skriver, och allt går att ångra | Gmail, Outlook | Ctrl+B, Ctrl+I, Ctrl+Z |
| Klistra in en skärmbild som bilaga, eller en länk på ett markerat ord | Gmail, Outlook | Ctrl+V |
| Engångskoder syns i notisen, och kopieras med ett tryck i mejlet | Apple Mail, Gmail | |
| Arkivera eller markera som läst direkt i notisen | Gmail på Android | |
| Dra in filer i mejlet, eller spara ett mejl som fil | Thunderbird, Apple Mail | |
| Högerklick för allt som går att göra, Skift och Ctrl för att markera flera | Thunderbird, Outlook, Apple Mail | |
| Markera alla i en mapp eller sökning, även de som ligger längre ner, och töm papperskorgen eller skräpposten | Gmail | Ctrl+A |
| Skriv ut hela samtalet eller ett enda mejl, eller spara det som PDF, med webbläsarens utskrift | Alla stora klienter | Ctrl+P |
| Dra mejl till en mapp, arkivet eller papperskorgen | Alla stora klienter | |
| Större eller mindre text i mejlen, och en tätare lista | Gmail, Thunderbird, Outlook | Ctrl +/− |
| Mejl hämtas och skickas när fönstret är stängt | Thunderbird, Outlook | |

| Skriva | Ctrl+K |
|---|---|
| ![Agenten har skrivit ett utkast](docs/skriv.png) | ![Paletten](docs/palett.png) |

| Fråga om alla mejl | En person |
|---|---|
| ![Agenten svarar på när tåget går](docs/fraga.png) | ![Senaste samtalen och filerna med en person](docs/person.png) |

## AI-agenten

![Sammanfattning av ett samtal](docs/agenten.png)

Finns agenten från LFS-bygget (`/etc/ai/agent.toml`) på datorn kan den:

- **sammanfatta** ett samtal, med vad du ska göra och när
- **föreslå tre svar** att välja mellan och ändra i
- **skriva åt dig** från några ord, eller göra ditt utkast kortare, vänligare,
  mer formellt, rättstavat eller på engelska. Ångra tar tillbaka det gamla
- **låta som du**: kryssa för det, så läser den några mejl du har skickat, helst
  till samma mottagare, och skriver på samma sätt
- **översätta** ett mejl
- bedöma om ett mejl **är äkta**
- berätta om **dagens post** i korthet
- ta reda på **vem som väntar på svar**, det mest brådskande först, och **vem som
  inte har svarat dig**
- **hitta datum och tider** i ett mejl och göra dem till händelser, som du
  lägger i Google Kalender eller Outlook med ett tryck, eller sparar som fil
- **städa inkorgen**: förslag för varje mejl, som du bockar av
- **svara på frågor** om samtalet eller listan, och på följdfrågor
- **svara på frågor om alla dina mejl**, som *när går tåget?* eller *vad kostade
  elen i höstas?* Kuvert letar fram mejlen på datorn, och svaret visar vilka det
  bygger på
- **läsa bilagorna** också, om du kryssar för det: PDF, Word, Excel, PowerPoint,
  LibreOffice och vanlig text
- **granska utkastet** innan du skickar: frågor som du inte har svarat på, en
  bilaga som saknas, fel namn eller datum
- **hitta** mejl utifrån vad du minns: skriv det i Ctrl+K eller i sökfältet

![Förslag för hela inkorgen, att bocka av](docs/stada.png)

Ett mejl kan vara skrivet för att lura en AI. Därför gäller det här:

- **Agenten har inga verktyg här.** Varje fråga får en egen session utan
  tillägg, filer eller terminal. Försöker den ändå använda något avbryts svaret.
- **Den skickar och raderar aldrig.** Svar hamnar i ett utkast, och städningen
  görs först när du trycker.
- **Den läser bara det du frågar om**, och panelen säger hur många mejl det var
  och vem som läste dem. Första gången, och varje gång det blir någon annan som
  svarar, får du godkänna det först.
- **Bara på den här datorn** är ett val i inställningarna: då läses mejl endast
  när den lokala modellen är på (`ai-local on`).
- Engångskoder, lösenord och det som står efter `?` i länkar tas bort innan
  något skickas, liksom det som `[privacy]` i `agent.toml` nämner.
- Länkar i agentens svar går inte att trycka på.
- Goose sparar själv sina tio senaste frågor till modellen i
  `~/.local/state/goose/logs`, som bara du kan läsa. Där kan alltså text ur
  mejl ligga kvar en tid.

## I bakgrunden

Stänger du fönstret fortsätter Kuvert att hämta och skicka mejl, och säger till
när det kommer något. **Ctrl+Q** avslutar helt. I inställningarna går det att
stänga av, och att låta Kuvert börja när du loggar in på datorn. Från en
terminal:

```bash
kuvert --background
```

```bash
kuvert --quit
```

## Säkerheten

![Varning för ett mejl som inte är äkta](docs/varning.png)

- **Inget lösenord.** Inloggningen sker i webbläsaren (OAuth 2 med PKCE), och
  nyckeln ligger i nyckelringen. Utan nyckelring sparas inget.
- **Mejlen på disken är krypterade** (SQLCipher), med en nyckel i nyckelringen.
- **Blir filen med mejlen skadad** lagar Kuvert den vid start: mejlen hämtas på
  nytt, och konton, utkast, mallar och grupper räddas ur den gamla. Går något
  inte att läsa ligger den skadade filen kvar i 30 dagar.
- **All trafik är krypterad**, och servrarnas certifikat kontrolleras.
- **Ingen webbmotor.** HTML-mejl görs om till text, tabeller, knappar och bilder
  som Kuvert ritar själv. Skript och formulär kan inte köras. *Visa som
  avsändaren ritat det* öppnar en tvättad kopia i webbläsaren, som bara hämtar
  bilder om du har tillåtit det.
- **Falska avsändare märks ut** med hjälp av SPF, DKIM och DMARC, liksom svar
  som går någon annanstans och namn som ser ut som en annan adress.
- **Länkar** visas med sin riktiga adress innan de öppnas, om något är konstigt.
  Spårningsdelar i länken tas bort.
- **Texten i bilagor** läses av en egen process, som bara får själva filen och
  inte mer än 1 GB minne och tio sekunder.
- **Farliga bilagor** (program och skript) öppnas inte, bara sparas.
- Mejlen du skickar avslöjar varken datorns namn eller vilket program du har.

Kuvert skickar ingen statistik någonstans.

## Bygg

Rust 1.97 eller nyare, och utvecklingsfilerna till libxkbcommon, Wayland och
OpenSSL:

```bash
cargo build --release --locked
```

I LFS: se [packaging/lfs](packaging/lfs/README.md).

Titta på programmet med påhittade mejl, utan konto (behöver Dovecot och Pythons
`websockets`):

```bash
tools/demo.sh
```

Alla kontroller:

```bash
tools/kontroll.sh
```

## Så är det byggt

- `crates/core`: motorn, utan gränssnitt. OAuth, IMAP, SMTP, databasen, tolkning
  av mejl och frågorna till agenten (ACP, som goose talar).
- `src`: fönstret.
- `tests`: en låtsas-Google och en låtsas-Microsoft framför en riktig
  IMAP-server (Dovecot), en låtsasagent, och påhittade mejl.

## Begränsningar

- Snooze, påminnelser, mallar, grupper, sparade sökningar, blockeringar, *skicka senare*
  och vad som alltid går till en mapp finns bara på den här datorn, och sköts när
  Kuvert är igång, med eller utan fönster.
- Stavningskontrollen använder datorns ordlistor (hunspell). Finns ingen för
  språket markeras inget.
- Bara Google och Microsoft. Någon egen kalender eller adressbok finns inte.
- Provat mot testservrarna, ännu inte mot riktiga konton hos Google och
  Microsoft.

Licens: GPL-3.0-or-later. Stil, ikoner och en del annat kommer från
[Hylla](https://github.com/felixarvid2/Linux-file-manager).
