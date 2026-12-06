#!/usr/bin/env python3
"""Generate a flat GitHub Wiki tree from the MkDocs sources.

Usage: python3 -I scripts/docs-to-wiki.py OUTPUT_DIR

Reads `mkdocs.yml` (nav and nav_translations) and `docs/` from the repository
root (the parent directory of this script's directory) and writes Markdown
files into OUTPUT_DIR:

* Russian (default language) pages: `docs/X.md`, named from their path
  (`integrate/remnawave.md` -> `integrate-remnawave.md`); `docs/index.md` is `Home.md`.
* English pages: `docs/X.en.md`, with the same names prefixed `en-`.
* `_Sidebar.md` (Russian navigation first, then "English") and `_Footer.md`.

Relative `.md` links become wiki page links, links leaving `docs/` become
absolute GitHub `blob/dev` URLs, `--8<--` snippets are inlined and MkDocs-only
syntax (admonitions, attr_list heading ids) is converted. Standard library only.
"""

from __future__ import annotations

import html
import posixpath
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

REPO = "tr1gl1de/remnawave-subscription-gateway"
BLOB = f"https://github.com/{REPO}/blob/dev/"
LANGS = ("ru", "en")
FENCE = re.compile(r"^\s*(```|~~~)")
HEADING = re.compile(r"^(#{1,6})\s+(.*?)\s*$")
ATTR_ID = re.compile(r"\s*\{\s*#([A-Za-z0-9_\-]+)[^}]*\}\s*$")
LINK = re.compile(r"(?<!\!)\[((?:[^\[\]]|\[[^\]]*\])*)\]\(([^)\s]+)((?:\s+\"[^\"]*\")?)\)")
ADMONITION = re.compile(r'^(\s*)(!!!|\?\?\?\+?)\s+(\w[\w-]*)(?:\s+"([^"]*)")?\s*$')
SNIPPET = re.compile(r'^(\s*)--8<--\s+"([^"]+)"\s*$')


@dataclass
class Heading:
    text: str
    explicit_id: str | None

    @property
    def slug(self) -> str:
        return gh_slug(self.text)

    def matches(self, anchor: str) -> bool:
        return anchor in (self.explicit_id, self.slug)


@dataclass
class Page:
    rel: str  # path relative to docs/, language-neutral, e.g. "integrate/remnawave.md"
    lang: str
    wiki: str  # wiki page name without extension
    title: str = ""
    headings: list[Heading] = field(default_factory=list)


def gh_slug(text: str) -> str:
    """GitHub-style heading anchor (Unicode aware)."""
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = text.replace("`", "").replace("*", "").strip().lower()
    text = re.sub(r"[^\w\- ]", "", text)
    return text.replace(" ", "-")


def wiki_name(rel: str, lang: str) -> str:
    stem = rel[:-3]
    if stem == "index":
        name = "Home"
    elif stem.endswith("/index"):
        name = stem[: -len("/index")].replace("/", "-")
    else:
        name = stem.replace("/", "-")
    return name if lang == "ru" else f"en-{name}"


def strip_markup(text: str) -> str:
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    return text.replace("`", "").replace("**", "").strip()


# ---------------------------------------------------------------- mkdocs.yml


def parse_nav(mkdocs_yml: str) -> list:
    """Return nav as a list of ("page", rel) / ("link", title, url) / ("section", title, children)."""
    lines = mkdocs_yml.splitlines()
    start = next(i for i, l in enumerate(lines) if l.rstrip() == "nav:")
    items: list[tuple[int, str]] = []
    for line in lines[start + 1 :]:
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if not line.startswith(" "):
            break
        items.append((len(line) - len(line.lstrip()), line.strip()))

    def build(pos: int, indent: int) -> tuple[list, int]:
        out: list = []
        while pos < len(items) and items[pos][0] == indent:
            body = items[pos][1]
            assert body.startswith("- "), body
            body = body[2:].strip()
            if body.endswith(":"):
                title = body[:-1].strip()
                children, pos = build(pos + 1, items[pos + 1][0]) if pos + 1 < len(items) and items[pos + 1][0] > indent else ([], pos + 1)
                out.append(("section", title, children))
            elif ": " in body and re.match(r"https?://", body.split(": ", 1)[1].strip()):
                title, url = (x.strip() for x in body.split(": ", 1))
                out.append(("link", title, url))
                pos += 1
            elif ": " in body and body.split(": ", 1)[1].endswith(".md"):
                out.append(("page", body.split(": ", 1)[1].strip()))
                pos += 1
            else:
                out.append(("page", body))
                pos += 1
        return out, pos

    nav, _ = build(0, items[0][0])
    return nav


def parse_nav_translations(mkdocs_yml: str, locale: str) -> dict[str, str]:
    lines = mkdocs_yml.splitlines()
    for i, line in enumerate(lines):
        if re.match(rf"^\s*-\s*locale:\s*{locale}\s*$", line):
            for j in range(i + 1, len(lines)):
                if re.match(r"^\s*nav_translations:\s*$", lines[j]):
                    base = len(lines[j]) - len(lines[j].lstrip())
                    result = {}
                    for k in range(j + 1, len(lines)):
                        m = re.match(r"^(\s+)([^:#]+):\s*(.+?)\s*$", lines[k])
                        if not m or len(m.group(1)) <= base:
                            break
                        result[m.group(2).strip()] = m.group(3).strip()
                    return result
                if re.match(r"^\s*-\s*locale:", lines[j]):
                    break
    return {}


def nav_pages(nav: list) -> list[str]:
    out: list[str] = []
    for item in nav:
        if item[0] == "page":
            out.append(item[1])
        elif item[0] == "section":
            out.extend(nav_pages(item[2]))
    return out


# ------------------------------------------------------------------- content


def source_path(docs: Path, rel: str, lang: str) -> Path:
    return docs / (rel if lang == "ru" else rel[:-3] + ".en.md")


def expand_snippets(text: str, repo_root: Path) -> str:
    out = []
    for line in text.splitlines():
        m = SNIPPET.match(line)
        if m:
            indent = m.group(1)  # indented snippets (inside admonitions/details) keep their indent
            target = (repo_root / m.group(2)).resolve()
            if repo_root.resolve() not in target.parents:
                raise ValueError(f"snippet outside the repository: {m.group(2)}")
            out.extend((indent + l).rstrip() for l in target.read_text(encoding="utf-8").rstrip("\n").splitlines())
        else:
            out.append(line)
    return "\n".join(out) + "\n"


def collect_headings(text: str) -> list[Heading]:
    headings: list[Heading] = []
    in_fence = False
    for line in text.splitlines():
        if FENCE.match(line):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        m = HEADING.match(line)
        if m:
            raw = m.group(2)
            explicit = None
            a = ATTR_ID.search(raw)
            if a:
                explicit = a.group(1)
                raw = raw[: a.start()]
            headings.append(Heading(strip_markup(raw), explicit))
    return headings


def convert_blocks(text: str) -> str:
    """Strip attr_list heading ids; admonitions become blockquotes, `???`/`???+` details become <details>."""
    lines = text.splitlines()
    out: list[str] = []
    in_fence = False
    i = 0
    while i < len(lines):
        line = lines[i]
        if FENCE.match(line):
            in_fence = not in_fence
            out.append(line)
            i += 1
            continue
        if in_fence:
            out.append(line)
            i += 1
            continue
        m = HEADING.match(line)
        if m and ATTR_ID.search(m.group(2)):
            out.append(f"{m.group(1)} {ATTR_ID.sub('', m.group(2))}")
            i += 1
            continue
        adm = ADMONITION.match(line)
        if adm and adm.group(2).startswith("???"):
            # pymdownx.details: collapsible block -> <details> (GitHub wiki renders it); ???+ is open.
            indent, marker, kind, title = adm.groups()
            title = title if title is not None else kind.capitalize()
            i += 1
            body: list[str] = []
            while i < len(lines) and (not lines[i].strip() or lines[i].startswith(indent + "    ")):
                body.append(lines[i][len(indent) + 4 :] if lines[i].strip() else "")
                i += 1
            while body and not body[-1].strip():
                body.pop()
            inner = convert_blocks("\n".join(body)).strip("\n")
            open_attr = " open" if marker.endswith("+") else ""
            out.append(f"{indent}<details{open_attr}><summary>{html.escape(title, quote=False)}</summary>")
            out.append("")
            out.extend(f"{indent}{l}".rstrip() for l in inner.splitlines())
            out.append("")
            out.append(f"{indent}</details>")
            out.append("")
            continue
        if adm:
            indent, _, kind, title = adm.groups()
            title = title if title is not None else kind.capitalize()
            out.append(f"{indent}> **{title}**")
            out.append(f"{indent}>")
            i += 1
            while i < len(lines) and (not lines[i].strip() or lines[i].startswith(indent + "    ")):
                body = lines[i][len(indent) + 4 :] if lines[i].strip() else ""
                out.append(f"{indent}> {body}".rstrip() if body else f"{indent}>")
                i += 1
            while out and out[-1].strip() in ("", ">"):
                out.pop()
            out.append("")
            continue
        out.append(line)
        i += 1
    return "\n".join(out) + "\n"


def resolve_anchor(page: Page, anchor: str) -> str | None:
    for h in page.headings:
        if h.matches(anchor):
            return h.slug
    return None


def rewrite_links(text: str, rel: str, lang: str, pages: dict[tuple[str, str], Page], warnings: list[str] | None = None) -> str:
    """Rewrite relative links in `text` (the page `rel` in language `lang`)."""
    warnings = warnings if warnings is not None else []
    here = posixpath.dirname(rel)

    def sub(m: re.Match) -> str:
        label, target, title = m.group(1), m.group(2), m.group(3)
        if re.match(r"^[A-Za-z][A-Za-z0-9+.\-]*:", target) or target.startswith("//"):
            return m.group(0)
        path, _, anchor = target.partition("#")
        if not path:
            page = pages[(rel, lang)]
            resolved = resolve_anchor(page, anchor) if anchor else None
            if anchor and resolved is None:
                warnings.append(f"{rel}: unknown anchor #{anchor}")
                return label
            return f"[{label}](#{resolved}{title})"
        resolved_path = posixpath.normpath(posixpath.join(here, path))
        neutral = re.sub(r"\.en\.md$", ".md", resolved_path)
        if neutral.endswith(".md") and (neutral, lang) in pages:
            page = pages[(neutral, lang)]
            frag = ""
            if anchor:
                slug = resolve_anchor(page, anchor)
                if slug is None:
                    warnings.append(f"{rel}: unknown anchor {path}#{anchor}")
                else:
                    frag = f"#{slug}"
            return f"[{label}]({page.wiki}{frag}{title})"
        # Leaves the wiki: absolute URL into the repository (docs/ prefix restored).
        repo_path = posixpath.normpath(posixpath.join("docs", here, path))
        if repo_path.startswith("../"):
            warnings.append(f"{rel}: link escapes the repository: {target}")
            return m.group(0)
        suffix = f"#{anchor}" if anchor else ""
        return f"[{label}]({BLOB}{repo_path}{suffix}{title})"

    out_lines = []
    in_fence = False
    for line in text.splitlines():
        if FENCE.match(line):
            in_fence = not in_fence
            out_lines.append(line)
        elif in_fence:
            out_lines.append(line)
        else:
            out_lines.append(LINK.sub(sub, line))
    return "\n".join(out_lines) + "\n"


# ---------------------------------------------------------------- generation


def sidebar_block(nav: list, lang: str, pages: dict[tuple[str, str], Page], translations: dict[str, str], depth: int = 0) -> list[str]:
    lines: list[str] = []
    pad = "  " * depth
    for item in nav:
        if item[0] == "page":
            if item[1] == "index.md":
                continue
            p = pages[(item[1], lang)]
            lines.append(f"{pad}- [{p.title}]({p.wiki})")
        elif item[0] == "link":
            title = translations.get(item[1], item[1]) if lang == "ru" else item[1]
            lines.append(f"{pad}- [{title}]({item[2]})")
        else:
            title = translations.get(item[1], item[1]) if lang == "ru" else item[1]
            lines.append(f"{pad}- **{title}**")
            lines.extend(sidebar_block(item[2], lang, pages, translations, depth + 1))
    return lines


def generate(repo_root: Path, out_dir: Path) -> list[str]:
    docs = repo_root / "docs"
    mkdocs = (repo_root / "mkdocs.yml").read_text(encoding="utf-8")
    nav = parse_nav(mkdocs)
    translations = parse_nav_translations(mkdocs, "ru")
    rels = nav_pages(nav)

    texts: dict[tuple[str, str], str] = {}
    pages: dict[tuple[str, str], Page] = {}
    for rel in rels:
        for lang in LANGS:
            src = source_path(docs, rel, lang)
            text = expand_snippets(src.read_text(encoding="utf-8"), repo_root)
            page = Page(rel, lang, wiki_name(rel, lang))
            page.headings = collect_headings(text)
            first = next((h for h in page.headings), None)
            page.title = first.text if first else page.wiki
            pages[(rel, lang)] = page
            texts[(rel, lang)] = text

    warnings: list[str] = []
    out_dir.mkdir(parents=True, exist_ok=True)
    for (rel, lang), text in texts.items():
        body = rewrite_links(convert_blocks(text), rel, lang, pages, warnings)
        (out_dir / f"{pages[(rel, lang)].wiki}.md").write_text(body, encoding="utf-8")

    side = ["### [" + pages[("index.md", "ru")].title + "](Home)", ""]
    side += sidebar_block(nav, "ru", pages, translations)
    side += ["", "### English", "", f"- [{pages[('index.md', 'en')].title}](en-Home)"]
    side += sidebar_block(nav, "en", pages, translations)
    (out_dir / "_Sidebar.md").write_text("\n".join(side) + "\n", encoding="utf-8")

    footer = (
        "Эта вики генерируется автоматически из каталога `docs/` ветки `dev`. "
        "Не редактируйте её здесь: правки вносятся в "
        f"[docs/](https://github.com/{REPO}/tree/dev/docs).\n\n"
        "This wiki is generated from `docs/` on the `dev` branch. Do not edit it here: "
        f"make changes in [docs/](https://github.com/{REPO}/tree/dev/docs).\n"
    )
    (out_dir / "_Footer.md").write_text(footer, encoding="utf-8")
    return warnings


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: python3 -I scripts/docs-to-wiki.py OUTPUT_DIR", file=sys.stderr)
        return 2
    repo_root = Path(__file__).resolve().parent.parent
    out_dir = Path(argv[1])
    warnings = generate(repo_root, out_dir)
    for w in warnings:
        print(f"warning: {w}", file=sys.stderr)
    print(f"wrote {len(list(out_dir.glob('*.md')))} files to {out_dir}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
