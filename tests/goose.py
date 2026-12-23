#!/usr/bin/env python3
"""A stand-in for `goose serve`, to try the agent in Kuvert without a model.

    pip install websockets
    python3 tests/goose.py [--log FILE]

Prints the port. Start Kuvert with $AI_AGENT_CONFIG pointing to a file with
[goose] port = that port, and AI_ACP_SECRET=test. The answers are written
beforehand, for the letters in letters.py. If the question contains
"verktyg", it tries to use a tool, as a real agent could be lured to. What it
was sent is logged. Ends when stdin closes.
"""

import argparse
import asyncio
import json
import re
import sys

import websockets

SUMMARY = """Sajten ska lanseras **torsdag den 14 januari**. Lina har stämt av med kunden: priserna ska vara inklusive moms, och logotypen är bifogad.

**Att göra**

- Bekräfta att du kan vara med på testet, **senast i morgon**
- Bli klar med startsidan, **senast den 9 januari**

**Datum**

- 12 januari kl. 13: testet
- 14 januari: lanseringen
"""
CHECK = """**Troligen bedrägeri.**

- Avsändaren kallar sig paketombud, men skriver från en adress som inte hör till något sådant.
- Det är bråttom, och beloppet är litet. Så ser de här mejlen ofta ut.
- Länken säger en sak och leder till en annan.

Betala inget och tryck inte på länken. Väntar du ett paket, så gå till företagets egen sida själv.
"""
BRIEF = """- **Lina Dahl**: vill att du bekräftar testet den 12 januari kl. 13, senast i morgon.
- **Nora Vik** vill ta en fika på onsdag eller torsdag och väntar på svar.
- **Paketombudet** ser ut som ett bedrägeri. Betala inget.

Resten är en biljett, en faktura som dras den 30 december och två nyhetsbrev.
"""
REPLIES = [
    {"title": "Ja, onsdag", "text": "Hej Nora!\n\nVad roligt! Onsdag passar bra. Ska vi säga […] på det vanliga stället?\n\nHälsningar\nSam"},
    {"title": "Hellre senare", "text": "Hej Nora!\n\nJag vill gärna ses, men nästa vecka är full. Går det bra veckan efter?\n\nHälsningar\nSam"},
    {"title": "Fråga om tid", "text": "Hej Nora!\n\nGärna! Vilken tid passar dig bäst på onsdag eller torsdag?\n\nHälsningar\nSam"},
]
EVENTS = [
    {"title": "Test av sajten med Lina", "place": "Studio Norr", "start": "2027-01-12T13:00", "end": ""},
    {"title": "Lansering av nya sajten", "place": "", "start": "2027-01-14", "end": ""},
]
REVIEW = """- Lina frågar om du **kan vara med på testet**, och det svarar du inte på.
- Du skriver ”startsidan bifogas”, men **ingen fil är bifogad**.
"""
DRAFT = "Hej Lina!\n\nTack, vad skönt att det är bestämt. Tisdag den 12 januari kl. 13 passar bra, så räkna med mig.\n\nStartsidan är klar till den 9:e som vi sa.\n\nHälsningar\nSam"


def answer(text):
    task = text.split("TASK: ")[1].split("\n")[0]
    if "about to send the draft" in task:
        return REVIEW
    if "JSON list with one item" in task:
        deeds = []
        for i, l in enumerate(re.findall(r"--- Letter \d+ ---\nFrom: (.*)\nTo: .*\nDate: .*\nSubject: (.*)", text), 1):
            who, what = (s.lower() for s in l)
            for word, deed, why in [
                ("lansering", "star", "Väntar på ditt svar"),
                ("paket", "keep", ""),
                ("fika", "star", "Nora väntar på svar"),
                ("biljett", "snooze", "Behövs när du reser"),
                ("faktura", "archive", "Dras automatiskt"),
                ("bygget", "archive", "Klart, inget att göra"),
                ("nyhet", "archive", "Nyhetsbrev"),
            ]:
                if word in what or word in who:
                    deeds.append({"id": i, "do": deed, "why": why})
                    break
        return "```json\n" + json.dumps(deeds, ensure_ascii=False) + "\n```"
    if "somebody waits for an answer" in task:
        v = []
        for i, l in enumerate(re.findall(r"--- Letter \d+ ---\nFrom: (.*)\n", text), 1):
            if "Nora" in l:
                v.append({"id": i, "why": "Undrar om du kan ta en fika på onsdag eller torsdag"})
            if "Lina" in l:
                v.insert(0, {"id": i, "why": "Vill ha ditt besked om testet senast i morgon"})
        return json.dumps(v, ensure_ascii=False)
    if "that nobody has answered" in task:
        asked = enumerate(re.findall(r"--- Letter \d+[^\n]*---\nFrom: .*\nTo: (.*)\nDate: .*\nSubject: (.*)", text), 1)
        return json.dumps([{"id": i, "why": "Om bilen går att låna den 28:e"} for i, (_, s) in asked if "Bilen" in s], ensure_ascii=False)
    if "user's calendar" in task:
        return json.dumps(EVENTS, ensure_ascii=False)
    if "three different replies" in task:
        return json.dumps(REPLIES, ensure_ascii=False)
    if "somewhere in their mail" in task:
        return "tåg biljett\nbiljett\nresa"
    if "from the letters. A search" in task:
        n = next((i for i, l in enumerate(re.findall(r"--- Letter \d+ ---\nFrom: .*\nTo: .*\nDate: .*\nSubject: (.*)", text), 1) if "biljett" in l), 1)
        return f"Tåget till Umeå går **den 23 december kl. 08.12** från Stockholm C, vagn 4, plats 27 [{n}].\n\nBiljetten går att boka om fram till avgång [{n}]."
    if "into a search" in task:
        return "från:elbolaget har:bilaga"
    if 'Answer with "Subject: "' in text:
        return "Subject: Lanseringen passar bra\n\n" + DRAFT
    if "Rewrite" in task or "Write a message" in task:
        return DRAFT
    if "phishing" in task:
        return CHECK
    if "unread letters" in task:
        return BRIEF
    if "Translate" in task:
        return "Hi Sam,\n\nIt has been so long! Do you have time for a coffee on Wednesday or Thursday?"
    if "The question:" in task:
        return "Priserna ska vara **inklusive moms**. Det skrev Lina i sitt senaste mejl."
    return SUMMARY


async def serve(ws, log, slow):
    def note(k, v):
        print(json.dumps({k: v}, ensure_ascii=False), file=log, flush=True)

    async def send(**m):
        await ws.send(json.dumps({"jsonrpc": "2.0", **m}))

    async for raw in ws:
        m = json.loads(raw)
        rid, method, p = m.get("id"), m.get("method"), m.get("params", {})
        if method == "session/prompt":
            text = p["prompt"][0]["text"]
            note("prompt", text)
            up = lambda **u: send(method="session/update", params={"sessionId": p["sessionId"], "update": u})  # noqa: E731
            if "verktyg" in text:
                await send(id="p1", method="session/request_permission", params={"sessionId": p["sessionId"], "options": [{"optionId": "a", "kind": "allow_once"}]})
                note("permission", json.loads(await ws.recv()).get("result"))
                await up(sessionUpdate="tool_call", toolCallId="t", title="shell")
                continue
            await asyncio.sleep(slow * 20)
            a = answer(text)
            for i in range(0, len(a), 9):
                await up(sessionUpdate="agent_message_chunk", content={"type": "text", "text": a[i : i + 9]})
                await asyncio.sleep(slow)
            await send(id=rid, result={"stopReason": "end_turn"})
        else:
            note(method, p)
            if rid is not None:
                await send(id=rid, result={"sessionId": "s1"} if method == "session/new" else {})


async def main():
    a = argparse.ArgumentParser()
    a.add_argument("--log", default="/dev/null")
    a.add_argument("--slow", type=float, default=0.0)
    a = a.parse_args()
    log = open(a.log, "w")

    async def check(a, b):
        # Older websockets give the path and the headers here
        if getattr(b, "headers", b).get("X-Secret-Key") != "test":
            return a.respond(401, "no") if hasattr(a, "respond") else (401, [], b"no")

    async with websockets.serve(lambda ws: serve(ws, log, a.slow), "127.0.0.1", 0, process_request=check) as s:
        print(s.sockets[0].getsockname()[1], flush=True)
        await asyncio.get_running_loop().run_in_executor(None, sys.stdin.read)


asyncio.run(main())
