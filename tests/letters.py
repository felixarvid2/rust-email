"""Made-up mail. Nobody in it exists; the addresses are those set aside for
examples (RFC 2606), so nothing can be sent to anyone by mistake."""

import base64
import struct
import time
import zlib
from email.utils import formatdate

NOW = time.time()
HOUR, DAY = 3600, 86400
count = 0


def png(w, h, top, bottom):
    """A picture with one colour that goes over into another."""
    rows = b""
    for y in range(h):
        f = y / max(h - 1, 1)
        c = [int(a + (b - a) * f) for a, b in zip(top, bottom)]
        # Hills, so that there is something to see
        row = bytearray()
        for x in range(w):
            hill = h * (0.62 + 0.12 * ((x / w * 3) % 1 - 0.5) ** 2 * 4 - 0.1 * (x / w))
            row += bytes(int(v * 0.55) for v in c) if y > hill else bytes(c)
        rows += b"\0" + bytes(row)

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))

    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


def pdf(*lines):
    """A page with these lines of text."""
    text = b"BT /F 12 Tf 60 780 Td 18 TL " + b" ".join(b"(" + s.encode("cp1252") + b") Tj T*" for s in lines) + b" ET"
    parts = [
        b"<</Type/Catalog/Pages 2 0 R>>",
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>",
        b"<</Length %d>>stream\n" % len(text) + text + b"\nendstream",
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>",
    ]
    out, at = b"%PDF-1.4\n", []
    for i, p in enumerate(parts, 1):
        at.append(len(out))
        out += b"%d 0 obj" % i + p + b"endobj\n"
    table = b"".join(b"%010d 00000 n \n" % a for a in at)
    end = b"trailer<</Size %d/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF\n" % (len(parts) + 1, len(out))
    return out + b"xref\n0 %d\n0000000000 65535 f \n" % (len(parts) + 1) + table + end


def letter(who, subject, text=None, html=None, ago=0, to="Sam Ek <sam@example.com>", id=None, refs=(), headers=(), files=(), auth="pass", related=(), cc=None, invite=None):
    global count
    count += 1
    name, email = who
    domain = email.split("@")[1]
    id = id or f"{count}.{int(NOW)}@{domain}"
    enc = lambda s: s if s.isascii() else "=?utf-8?B?" + base64.b64encode(s.encode()).decode() + "?="  # noqa: E731
    h = [
        f"Received: from mx.{domain} by mx.example.com with ESMTPS id k{count:05};",
        *([f"Authentication-Results: mx.google.com; dkim={auth}; spf={auth}; dmarc={auth} header.from={domain}"] if auth else []),
        f"From: {enc(name)} <{email}>",
        f"To: {to}",
        *([f"Cc: {cc}"] if cc else []),
        f"Subject: {enc(subject)}",
        f"Date: {formatdate(NOW - ago, True)}",
        f"Message-ID: <{id}>",
        *([f"In-Reply-To: <{refs[-1]}>", "References: " + " ".join(f"<{r}>" for r in refs)] if refs else []),
        *headers,
        "MIME-Version: 1.0",
    ]

    def part(kind, body):
        b = base64.encodebytes(body.encode()).decode().replace("\n", "\r\n")
        return f"Content-Type: text/{kind}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{b}"

    def multi(kind, parts):
        b = f"=_{kind}{count}"
        return f'Content-Type: multipart/{kind}; boundary="{b}"\r\n\r\n' + "".join(f"--{b}\r\n{p}\r\n" for p in parts) + f"--{b}--\r\n"

    def file(name, mime, data, cid=None):
        how = f"Content-ID: <{cid}>\r\nContent-Disposition: inline" if cid else "Content-Disposition: attachment"
        if mime == "message/rfc822":
            return f"Content-Type: {mime}\r\nContent-Disposition: attachment\r\n\r\n{data.decode()}"
        b = base64.encodebytes(data).decode().replace("\n", "\r\n")
        return f"Content-Type: {mime}\r\n{how}; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{b}"

    body = part("plain", text or "") if html is None else part("html", html)
    if text and html:
        body = multi("alternative", [part("plain", text), body])
    if invite:
        body = multi("alternative", [body, part("calendar; method=REQUEST", invite)])
    if related:
        body = multi("related", [body, *(file(*r) for r in related)])
    if files:
        body = multi("mixed", [body, *(file(*f) for f in files)])
    return ("\r\n".join(h) + "\r\n" + body).encode(), {"when": NOW - ago}


def few():
    """For the tests: each with something that is looked for."""
    v = []
    anna, bo = ("Anna Åberg", "anna@example.org"), ("Bo Ek", "bo@example.net")
    a, m = letter(anna, "Middag på fredag?", "Hej!\n\nKan du komma på middag på fredag klockan sju?\n\nAnna", ago=3 * HOUR, id="middag@example.org")
    v.append(("google", "INBOX", a, m))
    a, m = letter(("Sam Ek", "sam@example.com"), "Re: Middag på fredag?", "Ja gärna!", ago=2 * HOUR, id="svar@example.com", refs=["middag@example.org"], to="Anna Åberg <anna@example.org>")
    v.append(("google", "Sent", a, {**m, "seen": True}))
    a, m = letter(bo, "Rapporten", html="<p>Här är <b>rapporten</b> om bryggan.</p>", ago=5 * HOUR, files=[("rapport.pdf", "application/pdf", b"%PDF-1.4 bryggan")])
    v.append(("google", "INBOX", a, m))
    a, m = letter(("Butiken", "nytt@example.net"), "Rea", html="<p>Allt ska bort</p><img src='https://t.example.net/o.gif' width=1 height=1>", ago=9 * HOUR, headers=["List-Unsubscribe: <https://example.net/u>"])
    v.append(("google", "INBOX", a, {**m, "seen": True}))
    a, m = letter(bo, "Ett gammalt mejl", "Om segelbåten", ago=400 * DAY)
    v.append(("google", "Archive", a, {**m, "seen": True}))
    a, m = letter(bo, "Till hotmail", "Hej Sam", ago=DAY, to="sam.ek@hotmail.example")
    v.append(("microsoft", "INBOX", a, m))
    return v


def demo():
    v = []

    def add(account, folder, l, **more):
        v.append((account, folder, l[0], {**l[1], **more}))

    me = ("Sam Ek", "sam@example.com")
    lina, omar, eva = ("Lina Dahl", "lina@studionorr.example"), ("Omar Haddad", "omar@studionorr.example"), ("Eva Berg", "eva.berg@example.org")
    team = "Sam Ek <sam@example.com>, Omar Haddad <omar@studionorr.example>"

    add("google", "INBOX", letter(lina, "Lanseringen: datum och ansvar", "Hej!\n\nKunden vill ha den nya sajten uppe före mässan. Jag föreslår att vi lanserar **torsdag den 14 januari** klockan 10.\n\n- Omar tar texterna, klara den 7 januari\n- Sam tar bilderna och startsidan, klara den 9 januari\n- Jag bokar testet med kunden\n\nSäg till om något krockar.\n\nLina", ago=26 * HOUR, to=team, id="l1@studionorr.example"), seen=True)
    add("google", "Sent", letter(me, "Re: Lanseringen: datum och ansvar", "Bra plan! Jag hinner startsidan till den 9:e, men behöver logotypen som SVG senast måndag.\n\nSam", ago=25 * HOUR, to="Lina Dahl <lina@studionorr.example>", cc="Omar Haddad <omar@studionorr.example>", id="l2@example.com", refs=["l1@studionorr.example"]), seen=True)
    add("google", "INBOX", letter(omar, "Re: Lanseringen: datum och ansvar", "Texterna är på god väg. En fråga: ska priserna vara med eller utan moms på sidan? Kunden sa olika saker på mötet.\n\n/Omar", ago=5 * HOUR, to="Sam Ek <sam@example.com>, Lina Dahl <lina@studionorr.example>", id="l3@studionorr.example", refs=["l1@studionorr.example", "l2@example.com"]), seen=True)
    add("google", "INBOX", letter(lina, "Re: Lanseringen: datum och ansvar", html="""<p>Hej båda!</p><p>Jag har pratat med kunden nu:</p><ul><li><b>Priserna ska vara inklusive moms.</b></li><li>Testet blir <b>tisdag den 12 januari kl. 13.00</b>. Kan du vara med då, Sam?</li><li>Logotypen som SVG ligger bifogad.</li></ul><p>Kan du bekräfta tiden senast i morgon, så skickar jag kallelsen?</p><p>Lina</p><blockquote type="cite"><p>Texterna är på god väg. En fråga: ska priserna vara med eller utan moms på sidan?</p></blockquote>""", ago=0.6 * HOUR, to=team, id="l4@studionorr.example", refs=["l1@studionorr.example", "l2@example.com", "l3@studionorr.example"], files=[("logotyp.pdf", "application/pdf", b"%PDF-1.4" + b" " * 48_000)]))

    begins = NOW - NOW % DAY + 6 * DAY + 12 * HOUR
    stamp = lambda t: time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(t))  # noqa: E731
    meeting = "\r\n".join(["BEGIN:VCALENDAR", "VERSION:2.0", "METHOD:REQUEST", "BEGIN:VEVENT", "UID:test1@studionorr.example", "SEQUENCE:0", "ORGANIZER;CN=Lina Dahl:mailto:lina@studionorr.example", "ATTENDEE;PARTSTAT=ACCEPTED;CN=Omar Haddad:mailto:omar@studionorr.example", "ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=Sam Ek:mailto:sam@example.com", f"DTSTART:{stamp(begins)}", f"DTEND:{stamp(begins + 5400)}", "SUMMARY:Test av nya sajten med kunden", "LOCATION:Studio Norr\\, Verkstadsgatan 4", "END:VEVENT", "END:VCALENDAR", ""])
    add("google", "INBOX", letter(lina, "Inbjudan: Test av nya sajten med kunden", "Vi går igenom sajten tillsammans med kunden. Ta med datorn!", ago=1.5 * HOUR, to=team, invite=meeting))
    add("google", "INBOX", letter(eva, "Bilder från stugan", html="<p>Hej Sam!</p><p>Här är en av bilderna från helgen. Vilket väder vi fick! Resten lägger jag upp när jag är hemma.</p><p><img src='cid:berg' width='560' alt='Utsikt från stugan'></p><p>Kram<br>Eva</p>", ago=3 * HOUR, related=[("utsikt.png", "image/png", png(1120, 520, (255, 170, 120), (90, 110, 190)), "berg")], files=[("bryggan.png", "image/png", png(900, 600, (120, 170, 220), (30, 70, 90))), ("elden.png", "image/png", png(600, 800, (60, 40, 70), (240, 130, 60)))]), starred=True)
    add("google", "INBOX", letter(("Paketombudet", "avisering@example.com"), "Ditt paket väntar på tullavgift", html="<p>Hej kund!</p><p>Ditt paket kan inte levereras förrän avgiften på 19 kr är betald. Betala inom 24 timmar, annars skickas paketet tillbaka.</p><p><a href='http://203.0.113.7/betala?id=99'>paket.example.com/betala</a></p>", ago=4 * HOUR, auth="fail"))
    add("google", "INBOX", letter(("Nora Vik", "nora.vik@example.org"), "Fika nästa vecka?", "Hej Sam,\n\nDet var så länge sedan! Har du tid för en fika på onsdag eller torsdag? Jag är i stan hela veckan.\n\nNora", ago=7 * HOUR))
    add("google", "INBOX", letter(("Tågbolaget", "bokning@example.net"), "Din biljett till Umeå", html="<h2>Tack för din bokning!</h2><table><tr><th>Avgång</th><th>Ankomst</th><th>Plats</th></tr><tr><td>08.12 Stockholm C</td><td>14.35 Umeå C</td><td>Vagn 4, 27</td></tr></table><p>Visa biljetten i appen eller skriv ut den.</p>", ago=9 * HOUR, files=[("biljett.pdf", "application/pdf", pdf("Biljett 7K4-221", "Tåg 566 mot Umeå, 23 december", "Stockholm C 08.12, spår 11", "Byte i Sundsvall 11.40 till 11.58", "Går att boka om fram till avgång."))]))
    add("google", "INBOX", letter(("Kodlagret", "notifications@example.dev"), "[studio/sajt] Bygget är klart", "Bygget av grenen startsida gick bra.\n\n42 prov, inga fel.", ago=10 * HOUR), seen=True)
    add("google", "INBOX", letter(("Elbolaget", "faktura@example.net"), "Faktura för november", "Din faktura på 412 kr finns bifogad. Den dras från ditt konto den 30 december.", ago=30 * HOUR, files=[("faktura-november.pdf", "application/pdf", pdf("Faktura november", "El 298 kWh, 367,00 kr", "Fast avgift, 45,00 kr", "Att betala 412,00 kr senast 30 december"))]), seen=True)
    news = ["List-Unsubscribe: <https://example.com/bort?id=7>, <mailto:bort@example.com?subject=bort>", "List-Unsubscribe-Post: List-Unsubscribe=One-Click", "List-Id: <nytt.example.com>"]
    add("google", "INBOX", letter(("Designbrevet", "hej@designbrevet.example"), "Fem typsnitt för läsbara gränssnitt", html="<h1>Veckans brev</h1><img src='https://bilder.example.com/topp.jpg' width='600' height='240' alt='Fem bokstäver i olika typsnitt'><p>Den här veckan tittar vi på typsnitt som är gjorda för skärmar, och varför <i>x-höjden</i> spelar större roll än man tror.</p><h2>Kort och gott</h2><ul><li><a href='https://designbrevet.example/1?utm_source=brev'>Så väljer du radavstånd</a></li><li><a href='https://designbrevet.example/2'>Kontrast som fungerar i solen</a></li></ul><img src='https://spion.example/open.gif?u=12' width='1' height='1'>", ago=12 * HOUR, headers=news))
    add("google", "INBOX", letter(("Friluftsbutiken", "nyheter@frilufts.example"), "Vinterrea: upp till hälften på allt", html="<h1>Vinterrea</h1><p>Skor, jackor och ryggsäckar.</p><img src='https://t.example.net/track/open?i=1'>", ago=33 * HOUR, headers=news), seen=True)
    add("google", "INBOX", letter(("Bostadsrättsföreningen Eken", "styrelsen@brfeken.example"), "Kallelse till årsmöte", "Hej!\n\nVälkommen till årsmötet den 21 januari kl. 18.30 i föreningslokalen. Motioner ska vara inne senast den 7 januari.\n\nStyrelsen", ago=2.2 * DAY), seen=True)
    support, _ = letter(("Fibernät", "support@fibernat.example"), "Sv: Routern startar om", html="<p>Hej Johan!</p><p>Prova att <b>uppdatera routern</b> enligt <a href='https://fibernat.example/guide'>guiden</a>. Byt annars nätdel.</p><p>Fibernät</p>", ago=6 * DAY, to="Johan Lund <johan.lund@example.org>", files=[("guide.pdf", "application/pdf", b"%PDF-1.4\n" + bytes(30_000))])
    add("google", "INBOX", letter(("Johan Lund", "johan.lund@example.org"), "Tack för hjälpen!", "Det löste sig. Jag är skyldig dig en lunch.\n\nJohan", ago=3.1 * DAY), seen=True)
    add("google", "Archive", letter(("Biblioteket", "noreply@bibliotek.example"), "Logga in på Mina sidor", "Hej!\n\nAnvänd den här koden för att logga in:\n\n482 913\n\nDen gäller i 10 minuter. Har du inte bett om den kan du strunta i det här mejlet.", ago=4 * DAY), seen=True)
    add("google", "Archive", letter(("Johan Lund", "johan.lund@example.org"), "Wifi på landet", "Vet du varför routern startar om hela tiden? Så här svarade supporten.", ago=5 * DAY, files=[("", "message/rfc822", support)]), seen=True)
    add("google", "Kvitton", letter(("Kaffebaren", "kvitto@example.net"), "Kvitto 45 kr", "Tack för besöket!", ago=6 * DAY), seen=True)
    add("google", "Sent", letter(me, "Re: Fika", "Vi hörs!", ago=40 * DAY, to="Nora Vik <nora.vik@example.org>"), seen=True)
    add("google", "Drafts", letter(me, "Presentkort till Karin", "Hej Eva!\n\nSka vi gå ihop om ett presentkort till mormor? Jag tänkte på", ago=6 * HOUR, to="Eva Berg <eva.berg@example.org>"), seen=True)
    add("google", "Sent", letter(me, "Till stugan", "Vi ses på fredag!", ago=9 * DAY, to="Eva Berg <eva.berg@example.org>"), seen=True)
    add("google", "Sent", letter(me, "Bilen i mellandagarna", "Hej Johan!\n\nSkulle jag kunna låna din bil den 28:e? Jag ska hämta en byrå i Sigtuna, och är tillbaka till kvällen.\n\nSam", ago=2.5 * DAY, to="Johan Lund <johan.lund@example.org>"), seen=True)
    hot = "sam.ek@hotmail.example"
    add("microsoft", "INBOX", letter(("Karin Ek", "karin.ek@example.org"), "Mormors kladdkaka", "Hej Sam!\n\nHär kommer receptet som du frågade om:\n\n2 ägg\n3 dl socker\n1,5 dl mjöl\n4 msk kakao\n100 g smör\n\n175 grader i 15 till 20 minuter. Den ska vara lite lös i mitten.\n\nPuss, mormor", ago=6 * HOUR, to=hot))
    add("microsoft", "INBOX", letter(("Biblioteket", "noreply@bibliotek.example"), "Dags att lämna tillbaka", "Två av dina lån ska lämnas tillbaka senast den 29 december.", ago=20 * HOUR, to=hot))
    add("microsoft", "INBOX", letter(("Gymmet", "hej@gym.example"), "Nya tider i januari", "Vi öppnar 05.30 på vardagar från den 4 januari.", ago=50 * HOUR, to=hot, headers=news), seen=True)
    return v
