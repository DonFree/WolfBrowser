"""Build WolfB's read-only EJDict-hand SQLite dictionary from a pinned GitHub archive."""
from __future__ import annotations

import argparse
import pathlib
import re
import sqlite3
import zipfile

REV = "bea8345bd7c1d094bb60f71972d2ed145c96f29f"
ROOT = f"EJDict-{REV}"
WORD = re.compile(r"[A-Za-z][A-Za-z '.-]{0,79}\Z")


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("archive", type=pathlib.Path)
    p.add_argument("dictionary", type=pathlib.Path)
    args = p.parse_args()

    terms: dict[str, dict[str, None]] = {}
    with zipfile.ZipFile(args.archive) as archive:
        for letter in "abcdefghijklmnopqrstuvwxyz":
            raw = archive.read(f"{ROOT}/src/{letter}.txt").decode("utf-8-sig")
            for line in raw.splitlines():
                if not line.strip():
                    continue
                aliases, meaning = line.split("\t", 1)
                meaning = " ".join(meaning.split())
                if not meaning:
                    continue
                for alias in aliases.split(","):
                    spelling = " ".join(alias.strip().replace("\u2019", "'").split())
                    if WORD.fullmatch(spelling):
                        terms.setdefault(spelling, {})[meaning] = None
    assert len(terms) > 45_000, "dictionary unexpectedly incomplete"

    with args.dictionary.open("xb"):
        pass
    with sqlite3.connect(args.dictionary) as db:
        db.executescript("""
            PRAGMA application_id = 0x57424431;
            PRAGMA user_version = 1;
            CREATE TABLE entries(term TEXT PRIMARY KEY, gloss TEXT NOT NULL) WITHOUT ROWID;
            CREATE INDEX entries_nocase ON entries(term COLLATE NOCASE);
        """)
        db.executemany(
            "INSERT INTO entries VALUES (?, ?)",
            ((term, " / ".join(terms[term])) for term in sorted(terms)),
        )
        db.commit()
        assert db.execute("PRAGMA quick_check").fetchone() == ("ok",)
        print(f"{len(terms)} terms, {args.dictionary.stat().st_size} bytes")


if __name__ == "__main__":
    main()
