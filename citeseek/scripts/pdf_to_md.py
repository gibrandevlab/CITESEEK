#!/usr/bin/env python3
# Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
"""Convert a PDF to per-page Markdown and print it as JSON."""

import json
import sys


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: pdf_to_md.py <file.pdf>", file=sys.stderr)
        return 2
    try:
        import pymupdf4llm
    except Exception as exc:  # pragma: no cover - reported to the Rust caller
        print(f"pymupdf4llm tidak dapat diimpor: {exc}", file=sys.stderr)
        return 1

    try:
        chunks = pymupdf4llm.to_markdown(sys.argv[1], page_chunks=True)
    except Exception as exc:
        print(f"gagal mengonversi PDF: {exc}", file=sys.stderr)
        return 1

    pages = []
    for position, chunk in enumerate(chunks, start=1):
        if isinstance(chunk, dict):
            text = chunk.get("text")
            if text is None:
                text = chunk.get("markdown", "")
        else:
            text = str(chunk)
        pages.append({"page": position, "markdown": text or ""})

    try:
        sys.stdout.reconfigure(encoding="utf-8")
    except Exception:
        pass
    json.dump(pages, sys.stdout, ensure_ascii=False)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
