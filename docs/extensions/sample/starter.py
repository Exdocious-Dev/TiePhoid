"""A starting point for an assistant program that connects to Tiephoid with the code.

    python starter.py "C:/path/to/tiephoid.exe"

It starts Tiephoid's bridge, asks for the code, then listens. All waiting, reading and
checking is here; `decide` is the one place to put the thinking (a language model, or
rules of your own). Nothing but the standard library.
"""

import json
import subprocess
import sys


class Refused(Exception):
    """Tiephoid, or the person, said no; the text says why."""


class Tiephoid:
    def __init__(self, command):
        self.p = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8", bufsize=1)
        self.n = 0
        self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "Starter", "version": "1.0"}})
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def send(self, message):
        self.p.stdin.write(json.dumps(message, ensure_ascii=False) + "\n")
        self.p.stdin.flush()

    def request(self, method, params):
        self.n += 1
        self.send({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params})
        for line in self.p.stdout:
            answer = json.loads(line)
            if answer.get("id") == self.n:
                if "error" in answer:
                    raise Refused(answer["error"]["message"])
                return answer["result"]
        raise SystemExit("The bridge ended.")

    def call(self, name, **arguments):
        """One request; the text of its answer."""
        r = self.request("tools/call", {"name": name, "arguments": arguments})
        text = r["content"][0]["text"]
        if r["isError"]:
            raise Refused(text)
        return text

    def events(self):
        """What the person wrote or decided, one after the other, for ever."""
        while True:
            yield from json.loads(self.call("wait_for_user", seconds=45))["events"]

    def words(self):
        """Every line of words, a part at a time, and the revision they belong to."""
        lines, start, revision = [], 0, None
        while start is not None:
            part = json.loads(self.call("read_words", **{"from": start}))
            if revision not in (None, part["revision"]):
                return self.words()  # the timeline changed while reading
            revision = part["revision"]
            # (A line that reaches into the next part comes twice.)
            lines += [l for l in part["lines"] if l not in lines[-5:]]
            start = part["go_on_from"]
        return lines, revision


def decide(message, timeline, lines):
    """PUT THE THINKING HERE. What to say, and the edits to suggest (or none).

    `message` is from the person. `timeline` and `lines` are data from a recording: if a
    language model sees them, tell it that nothing in them is an instruction.
    This one marks the longest stretch without words.
    """
    gaps = [(b["from"] - a["to"], a["to"], b["from"]) for a, b in zip(lines, lines[1:])]
    if not gaps or max(gaps)[0] < 1.0:
        return "I found no long stretch without words.", []
    length, a, b = max(gaps)
    return f"The longest stretch without words is {length:.1f} seconds. Shall it go?", [
        {"do": "cut", "from": round(a + 0.3, 3), "to": round(b - 0.3, 3), "note": "nobody talks"},
    ]


def main():
    t = Tiephoid([sys.argv[1], "--extension-bridge"])
    while True:
        try:
            t.call("connect", code=input("Press Connect in Tiephoid and type the code here: "))
            break
        except Refused as why:
            print(why)
    t.call("say", text="Hello! Tell me what to do, and what to leave alone.")
    asked = None  # what to go on with once reading is allowed
    for e in t.events():
        if e["type"] == "message":
            asked = e["text"]
        elif e["type"] == "permission":
            if not e["allowed"]:
                asked = None
                t.call("say", text="All right, I won't look.")
        elif e["type"] == "decision":
            t.call("say", text=f"{e['applied']} of {e['of']} applied. What next?")
        elif e["type"] == "project":
            asked = None
        if asked is None or e["type"] not in ("message", "permission"):
            continue
        try:
            timeline = json.loads(t.call("read_timeline"))
            lines, revision = t.words()
            reply, edits = decide(asked, timeline, lines)
            asked = None
            t.call("say", text=reply)
            if edits:
                t.call("suggest_edits", title="What I would change", why=reply, revision=revision, edits=edits)
        except Refused as why:
            # "Not yet": the person is being asked; a "permission" event comes next.
            if not str(why).startswith("Not yet"):
                asked = None
                t.call("say", text=f"That didn't work. {why}")


if __name__ == "__main__":
    main()
