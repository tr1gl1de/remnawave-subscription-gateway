"""Unit tests for scripts/docs-to-wiki.py (run: python3 -I scripts/test_docs_to_wiki.py)."""

import importlib.util
import re
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("docs_to_wiki", HERE / "docs-to-wiki.py")
d2w = importlib.util.module_from_spec(spec)
sys.modules["docs_to_wiki"] = d2w
spec.loader.exec_module(d2w)


def make_pages():
    def page(rel, lang, headings):
        p = d2w.Page(rel, lang, d2w.wiki_name(rel, lang))
        p.headings = [d2w.Heading(t, i) for t, i in headings]
        return p

    pages = {}
    for lang in ("ru", "en"):
        pages[("index.md", lang)] = page("index.md", lang, [("Home", None)])
        pages[("quickstart.md", lang)] = page("quickstart.md", lang, [("Quickstart", None), ("5. Block", "5-block")])
        pages[("api/index.md", lang)] = page("api/index.md", lang, [("API", None), ("Ошибки", "errors")])
        pages[("configure/environment.md", lang)] = page("configure/environment.md", lang, [("Env", None)])
    return pages


class WikiNames(unittest.TestCase):
    def test_names(self):
        self.assertEqual(d2w.wiki_name("index.md", "ru"), "Home")
        self.assertEqual(d2w.wiki_name("index.md", "en"), "en-Home")
        self.assertEqual(d2w.wiki_name("api/index.md", "ru"), "api")
        self.assertEqual(d2w.wiki_name("integrate/remnawave.md", "en"), "en-integrate-remnawave")


class LinkRewriting(unittest.TestCase):
    def setUp(self):
        self.pages = make_pages()

    def rw(self, text, rel="configure/environment.md", lang="ru"):
        warnings = []
        return d2w.rewrite_links(text, rel, lang, self.pages, warnings).rstrip("\n"), warnings

    def test_relative_page_link(self):
        out, w = self.rw("[x](../quickstart.md)")
        self.assertEqual(out, "[x](quickstart)")
        self.assertEqual(w, [])

    def test_language_follows_source(self):
        out, _ = self.rw("[x](../quickstart.md)", lang="en")
        self.assertEqual(out, "[x](en-quickstart)")

    def test_index_page(self):
        self.assertEqual(self.rw("[a](../api/index.md)")[0], "[a](api)")
        self.assertEqual(self.rw("[h](../index.md)")[0], "[h](Home)")

    def test_anchor_by_explicit_id_maps_to_github_slug(self):
        out, w = self.rw("[e](../api/index.md#errors)")
        self.assertEqual(out, "[e](api#ошибки)")
        self.assertEqual(w, [])

    def test_unknown_anchor_is_dropped_with_warning(self):
        out, w = self.rw("[e](../quickstart.md#nope)")
        self.assertEqual(out, "[e](quickstart)")
        self.assertEqual(len(w), 1)

    def test_in_page_anchor(self):
        out, _ = self.rw("[s](#5-block)", rel="quickstart.md")
        self.assertEqual(out, "[s](#5-block)")

    def test_external_and_mailto_untouched(self):
        text = "[a](https://example.com/x.md) [b](mailto:a@example.com)"
        self.assertEqual(self.rw(text)[0], text)

    def test_link_leaving_docs_becomes_blob_url(self):
        out, _ = self.rw("[c](../../CONTRIBUTING.md)")
        self.assertEqual(out, f"[c]({d2w.BLOB}CONTRIBUTING.md)")

    def test_non_page_inside_docs_becomes_blob_url(self):
        out, _ = self.rw("[f](../assets/file.txt)")
        self.assertEqual(out, f"[f]({d2w.BLOB}docs/assets/file.txt)")

    def test_code_fences_untouched(self):
        text = "```md\n[x](../quickstart.md)\n```"
        self.assertEqual(self.rw(text)[0], text)

    def test_link_with_code_label(self):
        out, _ = self.rw("[`X`](../quickstart.md)")
        self.assertEqual(out, "[`X`](quickstart)")


class Syntax(unittest.TestCase):
    def test_admonition_with_title(self):
        src = '!!! warning "Внимание"\n    Текст.\n\n    Ещё.\n\nДальше\n'
        out = d2w.convert_blocks(src)
        self.assertIn("> **Внимание**", out)
        self.assertIn("> Текст.", out)
        self.assertIn("> Ещё.", out)
        self.assertIn("\nДальше", out)

    def test_admonition_default_title(self):
        out = d2w.convert_blocks("!!! note\n    Body\n")
        self.assertTrue(out.startswith("> **Note**\n>\n> Body"))

    def test_details_becomes_html_details(self):
        src = '??? example "Полный файл"\n\n    ```nginx\n    a;\n\n    b;\n    ```\n\nДальше\n'
        out = d2w.convert_blocks(src)
        self.assertIn("<details><summary>Полный файл</summary>", out)
        self.assertIn("```nginx\na;\n\nb;\n```", out)
        self.assertIn("</details>\n\nДальше", out)
        self.assertNotIn("???", out)

    def test_details_open_variant(self):
        out = d2w.convert_blocks('???+ note "Т"\n    Текст\n')
        self.assertIn("<details open><summary>Т</summary>", out)
        self.assertIn("\nТекст\n", out)

    def test_indented_snippet_in_details_keeps_indent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "a.conf").write_text("x;\n\ny;\n")
            src = '??? example "T"\n\n    ```nginx\n    --8<-- "a.conf"\n    ```\n'
            out = d2w.convert_blocks(d2w.expand_snippets(src, root))
            self.assertIn("```nginx\nx;\n\ny;\n```", out)

    def test_heading_attr_id_stripped(self):
        self.assertEqual(d2w.convert_blocks("## Ошибки { #errors }\n"), "## Ошибки\n")

    def test_snippet_inlined(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "deploy").mkdir()
            (root / "deploy" / "a.yml").write_text("a: 1\nb: 2\n")
            out = d2w.expand_snippets('```yaml\n--8<-- "deploy/a.yml"\n```\n', root)
            self.assertEqual(out, "```yaml\na: 1\nb: 2\n```\n")

    def test_snippet_cannot_escape_repo(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(ValueError):
                d2w.expand_snippets('--8<-- "../etc/passwd"\n', Path(tmp))


class FullRun(unittest.TestCase):
    def test_generated_wiki_has_no_broken_links(self):
        root = HERE.parent
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            warnings = d2w.generate(root, out)
            self.assertEqual(warnings, [])
            names = {p.stem for p in out.glob("*.md")}
            self.assertIn("Home", names)
            self.assertIn("en-Home", names)
            self.assertIn("_Sidebar", names)
            self.assertIn("_Footer", names)
            for f in out.glob("*.md"):
                for target in re.findall(r"\]\(([^)\s]+)\)", f.read_text(encoding="utf-8")):
                    if re.match(r"^[a-z]+://|^#|^mailto:", target):
                        continue
                    self.assertIn(target.split("#")[0], names, f"{f.name} -> {target}")


class ExternalNavLinkTest(unittest.TestCase):
    def test_external_links_are_kept_out_of_pages(self):
        yml = "nav:\n  - API:\n      - api/index.md\n      - OpenAPI reference: https://example.com/openapi/\n"
        nav = d2w.parse_nav(yml)
        self.assertEqual(d2w.nav_pages(nav), ["api/index.md"])
        self.assertEqual(nav[0][2][1], ("link", "OpenAPI reference", "https://example.com/openapi/"))


if __name__ == "__main__":
    unittest.main()
