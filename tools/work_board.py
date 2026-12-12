"""Validate WORK.md, optionally generating an offline delivery board."""
import argparse
import datetime
from collections import Counter
from html import escape
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
STATES = ("Active", "Planned", "Review", "Checked", "Released", "Deferred")


def parse(text):
    rows = {}
    for line in text.split("## Requests\n", 1)[-1].split("\n## ", 1)[0].splitlines():
        if not line.strip() or line.startswith(("| ID |", "| ---")):
            continue
        if not line.startswith("|") or not line.endswith("|"):
            raise ValueError("Broken delivery board row")
        fields = [s.strip() for s in line.strip("|").split("|")]
        key = fields[0]
        if (len(fields) != 6 or not all(fields) or key in rows
                or not re.fullmatch(r"[A-Z]+-[0-9]{2,}", key) or fields[1] not in STATES):
            raise ValueError("Invalid or duplicate work item " + key)
        if fields[1] == "Released" and not re.search(r"dev\.\d+", fields[5]):
            raise ValueError("Missing release for " + key)
        if fields[1] == "Checked" and not re.search(r"(tools/|tests/|docs/|src/|[0-9a-f]{7})", fields[5]):
            raise ValueError("Missing verification for " + key)
        rows[key] = fields
    if not rows:
        raise ValueError("Empty delivery board")
    return rows


def keep_ids(before, after):
    lost = before.keys() - after.keys()
    if lost:
        raise ValueError(f"Keep previous work IDs and explain changes: {sorted(lost)}")


def render(rows, intro):
    counts = Counter(row[1] for row in rows.values())
    filters = "".join(f'<button aria-pressed="false" data-state="{s}">{s} · {counts[s]}</button>'
                      for s in STATES)
    cards = ""
    generated = datetime.datetime.now().astimezone().strftime("%Y-%m-%d %H:%M %Z")
    for key, state, owner, title, check, note in sorted(rows.values(), key=lambda row: STATES.index(row[1])):
        cards += f"""<article id="{key}" data-state="{state}">
<header><a href="#{key}">{key}</a> · {escape(owner)} <b>{state}</b></header>
<h2>{escape(title)}</h2><small>Acceptance</small><p>{escape(check)}</p>
<small>Evidence / next step</small><p>{escape(note)}</p></article>"""
    return """<!doctype html><html lang=en><meta charset=utf-8>
<meta name=viewport content="width=device-width,initial-scale=1"><title>DeskVM · Delivery</title>
<style>
*{box-sizing:border-box}body{margin:0 auto;background:#f3f5f8;color:#152334;font:16px/1.45 system-ui;max-width:1260px;padding:4vw}
a{color:#2856ae}h1{font-size:clamp(32px,5vw,54px);letter-spacing:-.05em;margin:12px 0}
small{font-size:11px;color:#51617a;letter-spacing:.09em;font-weight:700;text-transform:uppercase}
nav,header{display:flex;align-items:center;gap:8px;flex-wrap:wrap}nav{margin:24px 0}
input,button,article{border:1px solid #d7dfe9;background:white;border-radius:12px;padding:10px;font:inherit;color:inherit}
button{cursor:pointer;font-size:14px}button[aria-pressed=true]{background:#152334;color:white}input{min-width:120px;flex:1}
main{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(335px,100%),1fr));gap:16px}
article{padding:22px;overflow-wrap:anywhere}article:target{outline:3px solid #4772b2}
header{font-size:13px;color:#526277}b{margin-left:auto;background:#e5edff;color:#1b4786;padding:4px 9px;border-radius:7px}
[data-state=Released] b,[data-state=Checked] b{color:#00654d;background:#def5ed}
[data-state=Review] b{background:#fff2cc;color:#784700}
[data-state=Deferred] b{background:#eff1f4;color:#586379}
h2{font-size:21px;line-height:1.2;margin:22px 0}p{margin:4px 0 15px;font-size:15px}p:last-child{margin:4px 0}
</style><small>DeskVM / Engineering · Offline snapshot</small><h1>Delivery board</h1><p>""" + escape(generated) + ' · <a href="https://github.com/sofmase/deskvm/blob/main/WORK.md">Open tracker on GitHub</a></p>' + escape(intro) + """
<nav><button data-state="" aria-pressed="true">All · """ + str(len(rows)) + """</button>""" + filters + """
<input type=search aria-label="Search work items" placeholder="Search by topic or ID"></nav>
<p role=status></p><main>""" + cards + """</main><script>
const q=document.querySelector('input'), state=document.querySelector('[role=status]');
let selected='';
function update(){
let n=0;
for(const el of document.querySelectorAll('article')){
el.hidden=!!((selected && el.dataset.state!==selected)||!el.textContent.toLowerCase().includes(q.value.trim().toLowerCase()));
if(!el.hidden)n++
}
for(const b of document.querySelectorAll('button')) b.setAttribute('aria-pressed',b.dataset.state===selected);
state.textContent=n+' visible · Checked = verified locally · Released = verified download';
}
document.querySelectorAll('button').forEach(b=>b.onclick=()=>{selected=b.dataset.state;update()});
q.oninput=update;update()</script></html>"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--html", type=Path)
    args = parser.parse_args()
    text = (ROOT / "WORK.md").read_text()
    rows = parse(text)
    for rev in ("HEAD", "HEAD^"):
        try:
            old = subprocess.run(["git", "show", rev + ":WORK.md"], cwd=ROOT, capture_output=True, text=True)
        except FileNotFoundError:
            break
        if old.returncode != 0:
            continue
        keep_ids(parse(old.stdout), rows)
    if args.html:
        args.html.write_text(render(rows, re.sub(r"\[([^]]+)\]\([^)]+\)", r"\1", text.splitlines()[2]).replace("**", "")))
    print(len(rows), "requests", dict(Counter(row[1] for row in rows.values())))
