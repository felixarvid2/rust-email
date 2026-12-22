# Logga in med Google och Microsoft

Google och Microsoft släpper bara in program som de känner igen. Varje program
behöver därför ett eget klient-id. Kuvert har inget inbyggt: det skapas av den
som bygger programmet, är gratis och görs en gång. Sedan loggar du in med ett
tryck och din vanliga webbläsare, och Kuvert ser aldrig lösenordet.

Första gången du väljer *Logga in med Google* eller *Logga in med Microsoft*
frågar Kuvert efter id:t. Det går att ändra under *Inställningar > Programmets
id*, och sparas i `~/.config/kuvert/config.toml`.

## Google (Gmail)

1. Öppna [Google Cloud Console](https://console.cloud.google.com/) och skapa ett
   projekt, till exempel *Kuvert*.
2. Slå på **Gmail API** under *APIs & Services > Library*.
3. Öppna [Google Auth Platform](https://console.cloud.google.com/auth/overview).
   Välj **External** som målgrupp, och lägg till din egen adress under *Audience >
   Test users*.
4. Skapa en klient under [Clients](https://console.cloud.google.com/auth/clients),
   av typen **Desktop app**.
5. Klistra in *Client ID* och *Client secret* i Kuvert. Hemligheten är för
   skrivbordsprogram ingen riktig hemlighet, men Google kräver att den skickas med.

> **Sju dagar i testläge.** Så länge projektet står som *Testing* går
> inloggningen ut efter sju dagar, och Kuvert ber dig logga in igen. Trycker du
> på *Publish app* försvinner gränsen. Google visar då en varning om att appen
> inte är granskad när du loggar in. För eget bruk går du förbi den via
> *Advanced*. Ska andra använda samma id behöver appen granskas, eftersom full
> tillgång till Gmail räknas som begränsad behörighet.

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
