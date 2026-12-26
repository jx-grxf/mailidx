#!/usr/bin/env python3
"""Builds a made-up Mail folder for tests and benchmarks. No real mail is read.

usage: fake-mailbox.py <new folder> [messages]
then:  MAILIDX_MAIL_DIR=<folder> MAILIDX_INDEX=<folder>/index.sqlite mailidx index --rebuild
"""
import random
import sqlite3
import sys
import time
from pathlib import Path

root = Path(sys.argv[1])
count = int(sys.argv[2]) if len(sys.argv) > 2 else 100_000
if root.exists():
    sys.exit(f"{root} already exists")
rng = random.Random(7)
# Ten minutes apart, ending now, so "last 30 days" has mail in it.
STEP = 600
START = int(time.time()) - count * STEP

# Rare and common words, roughly like real text: a few appear everywhere, most hardly ever.
syllables = "ka lo mi ren sta vor bel tun gar ist hol den fi mu sa per ton wig len dor".split()
words = sorted({"".join(rng.choices(syllables, k=rng.randint(2, 4))) for _ in range(30_000)})
rng.shuffle(words)
weights = [1 / (i + 10) for i in range(len(words))]
stream = rng.choices(words, weights, k=2_000_000)

(root / "MailData").mkdir(parents=True)
db = sqlite3.connect(root / "MailData/Envelope Index")
db.executescript("""
PRAGMA journal_mode = WAL;
CREATE TABLE messages (ROWID INTEGER PRIMARY KEY, sender, subject_prefix, subject, summary, date_sent, date_received,
    mailbox, flags DEFAULT 0, read, flagged DEFAULT 0, deleted DEFAULT 0, size, conversation_id, list_id_hash,
    automated_conversation DEFAULT 0, global_message_id);
CREATE TABLE mailboxes (ROWID INTEGER PRIMARY KEY, url, total_count, unread_count, source);
CREATE TABLE labels (message_id INTEGER, mailbox_id INTEGER, PRIMARY KEY (message_id, mailbox_id)) WITHOUT ROWID;
CREATE TABLE addresses (ROWID INTEGER PRIMARY KEY, address, comment);
CREATE TABLE subjects (ROWID INTEGER PRIMARY KEY, subject);
CREATE TABLE summaries (ROWID INTEGER PRIMARY KEY, summary);
CREATE TABLE recipients (ROWID INTEGER PRIMARY KEY, message, address, type, position);
CREATE TABLE attachments (ROWID INTEGER PRIMARY KEY, message, attachment_id, name);
CREATE TABLE message_global_data (ROWID INTEGER PRIMARY KEY, model_category, model_high_impact, generated_summary);
CREATE TABLE generated_summaries (ROWID INTEGER PRIMARY KEY, summary);
CREATE INDEX messages_mailbox ON messages (mailbox, date_received);
CREATE INDEX messages_date ON messages (date_received);
CREATE INDEX messages_conversation ON messages (conversation_id);
CREATE INDEX recipients_message ON recipients (message);
CREATE INDEX attachments_message ON attachments (message);
CREATE INDEX labels_mailbox ON labels (mailbox_id);
""")
A, G = "11111111-0000-0000-0000-000000000001", "22222222-0000-0000-0000-000000000002"
boxes = [(1, A, "INBOX", None), (2, A, "Sent Messages", None), (3, A, "Archive", None),
         (4, G, "[Gmail]/All Mail", None), (5, G, "INBOX", 4), (6, G, "[Gmail]/Sent Mail", 4), (7, G, "Receipts", 4)]
db.executemany("INSERT INTO mailboxes VALUES (?, ?, 0, 0, ?)",
               [(i, f"imap://{u}/{p.replace('[', '%5B').replace(']', '%5D').replace(' ', '%20')}", s) for i, u, p, s in boxes])
people = [(i, f"{rng.choice(words)}.{i}@example.com", rng.choice(words).title()) for i in range(1, 3001)]
people[0] = (1, "me@example.com", "Me")
db.executemany("INSERT INTO addresses VALUES (?, ?, ?)", people)

data = {}
for i, u, p, s in boxes:
    if s is None:
        data[i] = root / u / "/".join(f"{seg}.mbox" for seg in p.split("/")) / "33333333-0000-0000-0000-000000000003/Data"
made = set()
rows = {k: [] for k in ("messages", "subjects", "recipients", "labels", "global")}
pos = 0
for n in range(1, count + 1):
    box = rng.choices((1, 2, 3, 4), (15, 10, 35, 40))[0]
    sent = box == 2 or (box == 4 and rng.random() < 0.1)
    sender, to = (1, rng.randint(2, 3000)) if sent else (rng.randint(2, 3000), 1)
    length = rng.randint(20, 250)
    pos = (pos + length) % (len(stream) - 300)
    subject = " ".join(stream[pos:pos + 5])
    body = " ".join(stream[pos + 5:pos + 5 + length])
    when = START + n * STEP
    rows["messages"].append((n, sender, "", n, None, when, when, box, 1, int(sent or rng.random() < 0.9), len(body), n // 3, n))
    rows["subjects"].append((n, subject))
    rows["recipients"].append((n, to, 0, 0))
    rows["global"].append((n, rng.randint(0, 3), 0))
    if box == 4:
        label = 6 if sent else rng.choice((5, 7, None))
        if label:
            rows["labels"].append((n, label))
    folder = data[box].joinpath(*reversed(str(n // 1000))) if n >= 1000 else data[box]
    folder = folder / "Messages"
    if folder not in made:
        folder.mkdir(parents=True, exist_ok=True)
        made.add(folder)
    unsubscribe = f"List-Unsubscribe: <https://example.com/u/{n}>\r\n" if n % 5 == 0 else ""
    mail = (f"From: {people[sender - 1][2]} <{people[sender - 1][1]}>\r\nTo: <{people[to - 1][1]}>\r\nSubject: {subject}\r\n"
            f"Message-ID: <{n}@example.com>\r\n{unsubscribe}MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n").encode()
    (folder / f"{n}.emlx").write_bytes(str(len(mail)).encode() + b"\n" + mail)
db.executemany("INSERT INTO messages (ROWID, sender, subject_prefix, subject, summary, date_sent, date_received, mailbox, flags, "
               "read, size, conversation_id, global_message_id) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)", rows["messages"])
db.executemany("INSERT INTO subjects VALUES (?, ?)", rows["subjects"])
db.executemany("INSERT INTO recipients (message, address, type, position) VALUES (?, ?, ?, ?)", rows["recipients"])
db.executemany("INSERT INTO labels VALUES (?, ?)", rows["labels"])
db.executemany("INSERT INTO message_global_data VALUES (?, ?, ?, NULL)", rows["global"])
db.commit()
print(f"{count} messages in {root}")
