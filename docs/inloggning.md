# Logga in med Google och Microsoft

Google och Microsoft släpper bara in program som de känner igen. Varje program
behöver därför ett eget klient-id. Kuvert har inget inbyggt: det skapas av den
som bygger programmet, är gratis och görs en gång. Sedan loggar du in med ett
tryck och din vanliga webbläsare, och Kuvert ser aldrig lösenordet.

Första gången du väljer *Logga in med Google* eller *Logga in med Microsoft*
frågar Kuvert efter id:t. Det går att ändra under *Inställningar > Programmets
id*, och sparas i `~/.config/kuvert/config.toml`.

## Google (Gmail)

Google har ett läge för eget bruk, *Personal*. Det ger id:t i ett steg, utan
granskning, varningar eller testanvändare, och inloggningen går inte ut efter
sju dagar. Det gäller **ett** konto. Har du flera Gmail-konton, se
[Flera Gmail-konton](#flera-gmail-konton) innan du börjar.

1. Logga in hos Google med **samma konto som du ska läsa i Kuvert**. Bara kontot
   som skapar id:t kan logga in med det.
2. Öppna [sidan för Personal-läget](https://console.cloud.google.com/auth/overview/personal)
   och låt den skapa ett nytt projekt.
3. Välj **Desktop app** som *Application type*. Lämna rutan *Use this client for
   an AI-powered agent* tom.
4. Godkänn villkoren och tryck **Continue**.
5. Klistra in *Client ID* och *Client secret* i Kuvert **innan du stänger Googles
   ruta**. Hemligheten visas bara den gången. *Download JSON* sparar en kopia.
6. Öppna [Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com),
   kontrollera högst upp att det nya projektet är valt och tryck **Enable**.
7. Tryck *Spara och logga in* i Kuvert.

Visar Google felet `client_user_mismatch` loggade du in med ett annat konto än
det som skapade id:t. Med ett jobb- eller skolkonto kan administratören behöva
godkänna appen.

Googles egen beskrivning: [Quick setup for personal use](https://support.google.com/cloud/answer/15544987#personal-mode-onboarding).

### Flera Gmail-konton

Då behövs läget *External*. Ett projekt i Personal-läget går inte att ändra i
efterhand, så skapa ett nytt.

1. Skapa ett projekt i [Google Cloud Console](https://console.cloud.google.com/)
   och slå på [Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com).
2. Öppna [Google Auth Platform](https://console.cloud.google.com/auth/overview) och
   tryck **Get started**. Välj **External** under *Audience*.
3. Lägg till alla dina adresser under *Audience > Test users > Add users*.
4. Tryck **Create client** under [Clients](https://console.cloud.google.com/auth/clients)
   och välj **Desktop app**.
5. Klistra in *Client ID* och *Client secret* i Kuvert. Har du redan ett id där
   byter du det under *Inställningar > Programmets id*.

> **Sju dagar i testläge.** Så länge projektet står som *Testing* går
> inloggningen ut efter sju dagar, och Kuvert ber dig logga in igen. Trycker du
> på *Publish app* försvinner gränsen, men Google varnar då för att appen inte är
> granskad när du loggar in. För eget bruk går du förbi varningen via *Advanced*.

## Microsoft (Hotmail, Outlook.com, Live)

1. Öppna [App registrations](https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade)
   och välj **New registration**.
2. Välj kontotypen som omfattar **både organisationer och personliga
   Microsoft-konton**.
3. Under *Authentication*: lägg till plattformen **Mobile and desktop
   applications** med adressen `http://localhost`. Tillåt också **public client
   flows**.
4. Klistra in *Application (client) ID* i Kuvert. Ingen hemlighet behövs.
5. **Slå på IMAP i Outlook.com**, som har det avstängt från början:
   *Inställningar > E-post > Vidarebefordran och IMAP > Låt enheter och appar
   använda IMAP*. Utan det lyckas inloggningen men inga mejl hämtas.

Jobb- och skolkonton fungerar bara om administratören tillåter IMAP och appen.

## Om det inte går

- **Outlook: "User is authenticated but not connected".** Inloggningen gick bra
  men Microsoft släpper inte in till inkorgen. Kontrollera först att IMAP är på
  (steg 5). Andra har fått det att fungera genom att lägga till en
  @outlook.com-adress som alias för kontot. Felet kommer och går hos Microsoft,
  och Kuvert fortsätter att försöka.
- **Outlook: mejl kommer men går inte att skicka.** Många konton som skapades
  under 2026 får inte skicka från andra program på det vanliga sättet (SMTP).
  Kuvert märker det och ber dig logga in igen. Då frågar Microsoft också om
  Kuvert får skicka mejl åt dig, och sedan går mejlen den vägen (Microsoft
  Graph). På ett sådant konto går det inte att skicka dolda kopior eller mer än
  3 MB.
- **Gmail: det går inte att arkivera.** Mappen *Alla mejl* är dold för andra
  program. Öppna Gmails inställningar, fliken *Etiketter*, och kryssa i *Visa i
  IMAP* för den.
- **Gmail: "Too many simultaneous connections" eller stopp en stund.** Google
  begränsar hur mycket ett konto får hämta per dag, för alla program
  tillsammans. Det går över av sig självt.

## Vad Kuvert får göra

Läsa, flytta, radera och skicka mejl i kontot, och se din adress. Inget annat:
inte kalender, kontakter eller filer. Det som behövs för att hämta mejl ligger i
nyckelringen (gnome-keyring). Logga ut i Kuvert, eller ta bort tillgången hos
[Google](https://myaccount.google.com/connections) eller
[Microsoft](https://account.live.com/consent/Manage).

## För den som paketerar

Id:n kan byggas in, så att den som installerar slipper stegen ovan:

```bash
KUVERT_GOOGLE_CLIENT_ID=… KUVERT_GOOGLE_CLIENT_SECRET=… KUVERT_MICROSOFT_CLIENT_ID=… cargo build --release --locked
```

Googles id måste då vara av typen *External* och granskat av Google, eftersom full
tillgång till Gmail räknas som begränsad behörighet. Ett id i Personal-läget
fungerar bara för den som skapade det.
