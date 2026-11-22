"""Refresh the bundled term names from VibeHub's official Chinese catalog pages."""
from collections import Counter
import json
import os
import re
import tempfile
from html.parser import HTMLParser
from pathlib import Path
from urllib.request import Request, urlopen

SITE = "https://vibe-hub.org"
OUTPUT = (Path(__file__).resolve().parents[1] /
          "crates/openless-core/src/prompts/vibehub_catalog.tsv")


def fetch(path):
    request = Request(SITE + path, headers={"Accept-Language": "zh-CN"})
    with urlopen(request, timeout=30) as response:
        return response.read().decode("utf-8")


class CatalogPage(HTMLParser):
    def __init__(self):
        super().__init__()
        self.entries = {}
        self.examples = {}
        self.example = None
        self.card = None
        self.names = None

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "article":
            self.card = attrs.get("data-id")
        elif self.card and tag == "div" and "card-tagline" in attrs.get("class", "").split():
            self.example = []
        elif self.card and tag == "h3":
            self.names = []
        elif self.names is not None and tag == "span":
            self.names.append(" / ")

    def handle_data(self, data):
        if self.names is not None:
            self.names.append(data)
        if self.example is not None:
            self.example.append(data)

    def handle_endtag(self, tag):
        if tag == "div" and self.example is not None:
            self.examples[self.card] = "".join(self.example)
            self.example = None
        if tag == "h3" and self.names is not None:
            name = "".join(self.names).strip()
            if not name or self.card in self.entries or any(c in name for c in "\r\n；"):
                raise ValueError(f"Invalid catalog entry: {self.card}")
            self.entries[self.card] = name
            self.names = None
        elif tag == "article":
            self.card = None


def build_catalog(manifest, read_page):
    rows = []
    seen = set()
    for group in manifest["taxonomy"]:
        key = group["id"]
        if not re.fullmatch(r"[a-z0-9-]+", key):
            raise ValueError(f"Invalid topic id: {key}")
        page = CatalogPage()
        page.feed(read_page("/" if key == "frontend" else f"/topics/{key}"))
        page.close()
        expected = sum(item["count"] for item in group["categories"])
        if not expected or len(page.entries) != expected or seen.intersection(page.entries):
            raise ValueError(f"Incomplete or duplicate entries in {key}")
        if page.entries.keys() != page.examples.keys():
            raise ValueError(f"Missing scenario for {key}")
        seen.update(page.entries)
        for entry, name in page.entries.items():
            # Index Chinese character pairs and Latin words; discard common
            # fragments across the catalog and never embed lesson prose.
            words = set()
            for span in re.findall(r"[一-鿿]+|[a-z0-9]+", page.examples[entry].lower()):
                if span.isascii():
                    if len(span) > 2:
                        words.add(span)
                else:
                    words.update(span[i:i+2] for i in range(len(span)-1))
            rows.append((group["title"], name, words))
    if not seen:
        raise ValueError("Empty catalog")
    frequency = Counter(word for _, _, words in rows for word in words)
    lines = ["\t".join((topic, name, " ".join(sorted(w for w in words if frequency[w] <= 8))))
             for topic, name, words in rows]
    return "\n".join(lines) + "\n", len(seen)


if __name__ == "__main__":
    path = "/.well-known/vibehub.json"
    manifest = json.loads(fetch(path))["data"]
    catalog, count = build_catalog(manifest, fetch)
    if json.loads(fetch(path))["data"]["revision"] != manifest["revision"]:
        raise RuntimeError("Catalog changed during refresh. Retry.")
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=OUTPUT.parent,
                                     delete=False) as tmp:
        tmp.write(catalog)
        os.fchmod(tmp.fileno(), 0o644)
    os.replace(tmp.name, OUTPUT)
    print(f"Saved {count} VibeHub terms, revision {manifest['revision']}")
