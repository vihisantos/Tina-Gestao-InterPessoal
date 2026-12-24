#!/usr/bin/env python3
"""Enforce documentation updates for product/runtime changes in pull requests."""
from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

base = os.environ.get("DOCS_DIFF_BASE")
head = os.environ.get("DOCS_DIFF_HEAD", "HEAD")
if not base:
    print("DOCS_DIFF_BASE is required", file=sys.stderr)
    sys.exit(2)

result = subprocess.run(
    ["git", "diff", "--name-only", "-z", f"{base}...{head}"],
    check=True,
    capture_output=True,
)
changed = [p for p in result.stdout.decode("utf-8").split("\0") if p]
docs = [
    p for p in changed
    if p.lower().endswith((".md", ".mdx", ".rst", ".adoc"))
    or p.startswith("docs/")
]
runtime_prefixes = (
    "src/",
    "src-tauri/src/",
    "src-frontend/src/",
    "migration/",
)
runtime_files = {
    "Cargo.toml",
    "Cargo.lock",
    "package.json",
    "package-lock.json",
    "src-tauri/Cargo.toml",
    "src-tauri/tauri.conf.json",
}
runtime = [
    p for p in changed
    if p.startswith(runtime_prefixes) or p in runtime_files
]

print(f"Arquivos alterados: {len(changed)}")
print(f"Arquivos de documentação alterados: {len(docs)}")
print(f"Arquivos de runtime/build alterados: {len(runtime)}")

if runtime and not docs and os.environ.get("DOCS_NOT_REQUIRED") != "true":
    print(
        "::error::Mudanças de runtime/build exigem atualização documental no mesmo PR. "
        "Se a alteração comprovadamente não muda comportamento, adicione o label "
        "'docs-not-required' ao PR."
    )
    for path in runtime:
        print(f"  - {path}")
    sys.exit(1)

# Validate relative file links in Markdown files changed by this PR.
link_pattern = re.compile(r"!?(?:\[[^\]]*\])\(([^)]+)\)")
errors: list[str] = []
for markdown in (p for p in docs if p in {"README.md", "ROADMAP.md", "docs/PLANO-MVP.md"}):
    source = Path(markdown)
    if not source.is_file():
        continue
    text = source.read_text(encoding="utf-8")
    for raw in link_pattern.findall(text):
        target = raw.strip().split(maxsplit=1)[0].strip("<>")
        if not target or target.startswith("#"):
            continue
        parsed = urlsplit(target)
        if parsed.scheme or parsed.netloc:
            continue
        path_part = unquote(parsed.path)
        if not path_part:
            continue
        candidate = Path(path_part.lstrip("/")) if path_part.startswith("/") else source.parent / path_part
        if not candidate.exists():
            errors.append(f"{markdown}: link local inexistente: {target}")

if errors:
    for error in errors:
        print(f"::error::{error}")
    sys.exit(1)

print("Docs diff e links locais: aprovados.")
