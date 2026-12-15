# Task: CiteSeek, a paper QA web app MVP in Rust

Build a web app where a user asks a research question, the app finds relevant
papers, and answers with citations. The user can save papers into topic
collections and chat with them, with every citation opening the original PDF
at the right page.

## 0. Working rules (read first, they override speed)

- Create everything in a new directory `citeseek/`. Do NOT modify existing
  files under `src/`, `tests/`, or `packages/` at the repository root.
- Work in the milestones of section 10, one at a time. Never write two
  unfinished modules in parallel.
- After each module run `cargo check`. After each milestone run `cargo test`.
  Do not start the next milestone until both pass.
- Add dependencies with `cargo add` (never type version numbers from memory).
  Commit `Cargo.lock`. Use only the crates in section 1; if another one is
  needed, say why before adding it.
- Before using a crate API you are unsure of, read its source in
  `~/.cargo/registry` or its generated docs. Do not guess signatures.
- Database is MySQL 8.0 in the existing Docker container `dev_mysql`
  (127.0.0.1:3306). Do not create containers and do not touch any database
  other than `citeseek` and `citeseek_test`. Never run database-creation SQL
  from code; `citeseek/sql/create_databases.sql` is for the user to run.
- Use `ON DUPLICATE KEY UPDATE` for upserts (row alias form, MySQL 8.0.19+).
  Never use `ON CONFLICT` or `RETURNING`.

### Anti-loop rules
- Fix the FIRST compiler error, then re-run `cargo check`.
- Maximum 3 fix attempts for the same error. After the 2nd, simplify the
  design (own the data, clone, make it sequential) instead of adding
  lifetimes or wrappers.
- After the 3rd, STOP. Report the full error, what you tried, and 2 options.
- Never "fix" an error by deleting a test, stubbing a feature, using
  `unsafe`, or swapping crates without reporting it.

### Ownership and async rules
- `reqwest::Client` and `sqlx::SqlitePool` are cheap to clone and already
  shareable. Clone them. Do NOT wrap them in `Arc<Mutex<_>>`.
- Put shared state in one `AppState: Clone`, passed with axum `State`.
- Pass owned values (`String`, `Vec<T>`) into async tasks. No structs with
  lifetime parameters.
- Prefer `futures::stream::iter(..).map(..).buffer_unordered(N)` over
  `tokio::spawn`.
- Never hold a lock guard or DB transaction across a network call.
- Stream PDF downloads to a temp file. Do not keep 50 MB buffers in memory.
- No `unwrap()`/`expect()` outside tests and startup.

## 1. Stack

- Rust stable, edition 2024, single binary crate.
- Web: `axum`, `tokio`.
- HTTP: `reqwest` (json, query, stream).
- DB: `sqlx` (`mysql` feature, tokio runtime). Use runtime queries
  (`sqlx::query`), NOT the `query!` macros, so no DATABASE_URL is needed to
  compile. Keep the `mysql-rsa` feature enabled so MySQL 8's default
  `caching_sha2_password` works over plain TCP. Schema is InnoDB + utf8mb4:
  vectors are `MEDIUMBLOB`, Markdown/text content is `LONGTEXT`, and indexed
  columns are `VARCHAR` (MySQL indexes need bounded lengths). SQLite is gone.
- `serde`, `serde_json`, `quick-xml`, `futures`, `thiserror`, `anyhow`,
  `tracing`, `tracing-subscriber`, `dotenvy`, `tempfile`, `uuid`, `sha2`.
  Enable the `multipart` feature of `axum`.
- Dev: `wiremock`.
- Frontend: one static `index.html` + plain JS `fetch`, embedded with
  `include_str!`. No build step, no template engine.
- LLM: OpenAI-compatible `/chat/completions`, called directly with `reqwest`.
- Embeddings: OpenAI-compatible `/embeddings`, default model `bge-m3`
  (e.g. served by Ollama). Do NOT use `candle`, ONNX, or any in-process ML.
- PDF to Markdown: `scripts/pdf_to_md.py` using `pymupdf4llm` with per-page
  chunks (`page_chunks=True`), run with `tokio::process::Command` and a
  timeout. It prints JSON `[{"page": 1, "markdown": "..."}]`, numbering pages
  by list position from 1. Pin the version in `requirements.txt` and check the
  installed version's docs. Note in the README that it is AGPL licensed.
  Do NOT use `pdfium-render`.
- PDF viewer: PDF.js loaded from jsDelivr at a pinned exact version.
- **The LLM and embedding model receive Markdown text only, never PDF files
  or page images.** The original PDF is kept only for the viewer.
- No async trait objects. Model paper sources as `enum Source` + `match`.

## 2. Configuration (provide `.env.example`, never hardcode keys)

```
LLM_API_KEY=
LLM_BASE_URL=https://api.openai.com/v1
LLM_MODEL=
EMBED_BASE_URL=http://localhost:11434/v1
EMBED_API_KEY=
EMBED_MODEL=bge-m3
CONTACT_EMAIL=
OPENALEX_API_KEY=
SEMANTIC_SCHOLAR_API_KEY=
NCBI_API_KEY=
DATABASE_URL=mysql://USER:PASSWORD@127.0.0.1:3306/citeseek
DATA_DIR=data
PYTHON_BIN=python3
BIND_ADDR=127.0.0.1:8000
```

API base URLs must be overridable in the config struct so tests can point
them at `wiremock`.

The user fills `.env` themselves; it is gitignored. The app refuses to start
without `DATABASE_URL`. Tests force the database name to `citeseek_test`
(derived from `DATABASE_URL` credentials) so the `citeseek` database is never
touched; when `DATABASE_URL` is unset the DB-backed tests skip with a message.

## 3. Prompts

Read `scaffold/prompts.py` and copy its prompts into `src/prompts.rs` as
`const` strings. It is the file whose docstring starts with "Prompt templates
for a two-stage paper-QA app". Do NOT use any other `prompts.py` (such as the
PaperQA one with `qa_prompt` and `pqac-` citation keys). Do not rewrite the
prompts' intent; you may add fields if needed.

Fill these placeholders with `.replace()`: `{n_queries}`, `{question}`,
`{max_select}`, `{papers}`, `{citation}`, `{text}`, `{context}`,
`{answer_length}`. The JSON braces in these prompts are literal; keep them.
Do not use `format!` with them. If the file is missing, STOP and ask. Do not
invent the prompts.

## 4. Paper sources

Verify each response shape against current official docs or a saved sample
before writing its parser. Every request has a timeout, a User-Agent with
CONTACT_EMAIL, and at most 3 retries with exponential backoff on 429/5xx.
Each source has its own rate limiter. One source failing must not fail the
whole search; report it as a warning.

**OpenAlex (primary, all fields)**
`GET https://api.openalex.org/works`
`search=<q>&filter=type:article|preprint&per-page=10`
`select=id,doi,title,publication_year,authorships,primary_location,best_oa_location,abstract_inverted_index,cited_by_count,type`
`api_key=<OPENALEX_API_KEY>`
The `mailto` polite pool was retired in February 2026; use the API key.
Journal: `primary_location.source.display_name`. PDF:
`best_oa_location.pdf_url`. Rebuild the abstract from
`abstract_inverted_index`. Any of these may be null.

**Crossref (bibliographic metadata)**
`GET https://api.crossref.org/works`
`query=<q>&filter=type:journal-article&rows=10&mailto=<email>`
`select=DOI,title,author,container-title,issued,abstract,URL`
Journal: `container-title[0]`. Year: `issued.date-parts[0][0]`. Abstract is
often missing. List queries: max 3 req/s with mailto, 1 req/s without.

**Semantic Scholar**
`GET https://api.semanticscholar.org/graph/v1/paper/search`
`query=<q>&limit=10`
`fields=title,abstract,year,venue,authors,externalIds,openAccessPdf,citationCount,url,tldr`
Max 1 req/s. Optional header `x-api-key`. A TLDR is not an abstract; never
cite it as paper text.

**arXiv (preprints)**
`GET https://export.arxiv.org/api/query`
`search_query=all:<q>&start=0&max_results=10&sortBy=relevance`
Atom XML. PDF: `https://arxiv.org/pdf/<id>`. One request every 3 seconds, no
parallel calls. Always show a "preprint" badge.

**PubMed / Europe PMC (biomedical)**
`GET https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi?db=pubmed&term=<q>&retmode=json&retmax=10`
`GET https://eutils.ncbi.nlm.nih.gov/entrez/eutils/efetch.fcgi?db=pubmed&id=<ids>&retmode=xml`
`GET https://www.ebi.ac.uk/europepmc/webservices/rest/search?query=<q>&format=json&pageSize=10&resultType=core`
`GET https://www.ebi.ac.uk/europepmc/webservices/rest/<PMCID>/fullTextXML`
NCBI: 3 req/s without a key, 10 with. Full text only for OA articles. Verify
the fullTextXML path form in the Europe PMC docs.

**Unpaywall (find an OA PDF from a DOI)**
`GET https://api.unpaywall.org/v2/<doi>?email=<email>`
`email` is required. Use `best_oa_location.url_for_pdf`. Call only for
selected or saved papers that have no PDF URL.

**DOAJ (optional, OA journals)**
`GET https://doaj.org/api/search/articles/<q>?pageSize=10`

## 5. Pipeline

### Ingestion (one function, used by every path)
1. Input: a PDF URL (OA link, then Unpaywall) or a user upload.
2. http/https only, 50 MB limit enforced while streaming, check `%PDF`.
   Store as `DATA_DIR/pdfs/<sha256>.pdf`. Never use a user-supplied filename.
3. Convert to Markdown per page. Empty result (scanned PDF): clear error, no
   OCR in this MVP.
4. Chunk inside each page, about 600 words with 75-word overlap, split on
   words, never on byte offsets. Every chunk keeps its page number.
5. Embed in batches. Store vectors in MySQL as little-endian f32 `MEDIUMBLOB`s,
   keyed by file hash + EMBED_MODEL. Never embed the same file twice.
6. Europe PMC XML is an alternative text source: convert it to Markdown, with
   no page numbers and no PDF viewer.

### Search and answer (search page)
1. Expand the question into 3-5 queries with QUERY_EXPANSION_PROMPT.
2. Search every enabled source with each query, within its rate limit.
3. Normalize into one `Paper` struct. Deduplicate by lowercase DOI (strip
   `https://doi.org/`), then by normalized title, keeping non-empty fields.
4. Apply filters (section 6). If more than 40 candidates remain, prefilter to
   40 by embedding similarity.
5. Rerank with PAPER_SELECT_PROMPT, at most 10 papers.
6. Ingest each selected paper. If no full text is available, use the abstract
   as one chunk and set `abstract_only = true`. These papers are cached but
   are NOT added to a collection until the user saves them.
7. Retrieve 12 chunks from the selected papers only, then run Answering.

### Chat (chat page)
1. The user picks one collection. Retrieval searches ONLY that collection.
2. For follow-up questions, rewrite the message into a standalone question
   using the last 3 turns (write this prompt yourself), then embed it.
3. Retrieve 12 chunks, then run Answering. No web search.

### Answering (shared)
1. Summarize each chunk with CHUNK_SUMMARY_SYSTEM + CHUNK_SUMMARY_PROMPT,
   requesting JSON. Drop relevance < 6.
2. Build context from DB data only, one key [S1], [S2], ... per chunk, with
   journal, year, DOI, and fulltext/abstract/preprint markers. Generate with
   ANSWER_PROMPT.
3. Validate citations: parse [S#] and remove keys not in the context. The app,
   not the model, adds page numbers, shown as `[S1, hal. 5]`. The source list
   is built from DB metadata and grouped by paper. If no valid citation
   remains, show the "not found" state.

Cosine ranking is plain Rust behind a small `VectorStore` trait.

## 6. Features

- **Filters:** year from/to, journal only (exclude preprints), PDF available.
  Send them to the APIs where supported and enforce them again locally.
- **Collections:** create, rename, delete; save a paper to one or more. Each
  collection has its own papers, chat and history, so two unrelated topics
  never mix.
- **Save PDF button** on each result card: choose a collection, then ingest.
  If there is no free PDF, show "Upload PDF" instead.
- **Own PDF upload** into a collection, with an optional DOI. With a DOI, fill
  metadata from Crossref; otherwise the user edits title, authors and year.
- **View quote:** clicking a citation opens a side panel with the Markdown
  chunk used and the original PDF at that page. Abstract-only sources show the
  abstract and say there is no page.
- **Export citations:** APA, IEEE and BibTeX, one paper or a whole collection,
  generated in Rust from metadata. Never use the LLM. Omit missing fields.
- **History:** store question, answer and sources per collection. Reuse a
  stored answer only if the question, filters, models and set of papers are
  unchanged; offer a "jalankan ulang" button.
- **Per-stage progress:** long tasks return a job id; the page polls
  `GET /api/jobs/{id}` for messages such as "membaca 4 dari 10 paper". Keep
  job state in MySQL.
- **Comparison table:** pick 2-8 papers in a collection. Columns: metode, data,
  hasil, keterbatasan. Fill them from retrieved chunks of each paper, with
  page numbers; write "tidak disebutkan" when there is no evidence. Export as
  CSV and Markdown.

## 7. Robustness

- Temperature 0. Parse LLM JSON defensively: strip code fences, retry once
  with a repair instruction, then return a user-visible error.
- No chunk passes the filter: return NO_EVIDENCE_MESSAGE and still show the
  papers.
- Clear errors for: no results, download failure, scanned PDF, missing env
  vars, converter or Python missing, unreachable embedding server, empty
  collection.
- One failed paper must not fail the whole job.
- Concurrency limit: 3 for LLM calls, 3 for downloads, 1 for conversion.

## 8. API and UI (UI text in Indonesian)

- Pages: `/` (search), `/chat`, `/koleksi`, `/riwayat`.
- JSON endpoints under `/api/` for search-and-answer, jobs, collections, save
  paper, upload, chat, history, export and compare. Serve PDFs by paper id
  only, never by path.
- Paper card: title, authors, journal, year, DOI link, PDF link, "Simpan PDF"
  or "Upload PDF", badges "hanya abstrak" and "preprint".
- Show "tidak ditemukan di konteks" instead of a made-up answer.
- Insert external and model text with `textContent`, never `innerHTML`.

## 9. Tests and docs

- Tests for: abstract reconstruction, dedupe, filters, per-page chunking
  (including non-ASCII text), citation validation and page mapping, collection
  isolation, citation export, and a full run with mocked LLM, embeddings,
  search, download and converter. No live network or API calls. DB-backed tests
  use the local MySQL `citeseek_test` database and skip when `DATABASE_URL` is
  unset.
- README.md: Python and Ollama setup, env vars, `cargo run`, architecture
  diagram, known limits (paywalled papers are abstract-only unless uploaded,
  no OCR, tables and equations may convert badly).

## 10. Milestones

1. Skeleton: config, errors, `GET /`. It compiles and runs.
2. Models, prompts, MySQL 8 schema (including collections).
3. OpenAlex, dedupe, filters, tests.
4. LLM client, query expansion, rerank.
5. Ingestion: download, upload, converter, chunking, embeddings, VectorStore.
6. Search and answer, progress, citation validation, search page.
7. Collections, save button, chat page, quote panel with PDF.js.
8. Mocked end-to-end test. **The MVP must be green here.**
9. History and citation export.
10. Comparison table.
11. Add sources one per step: Crossref, Semantic Scholar, arXiv, PubMed,
    Europe PMC, then DOAJ. If one hits the anti-loop limit, disable it, report
    it, and continue with the next.

## Acceptance criteria

- `cargo build`, `cargo test`, and `cargo clippy -- -D warnings` pass.
- `cargo run` starts the app.
- A search returns papers with journal/year/DOI (where the source has them)
  and a cited answer; every citation maps to a displayed source.
- A saved or uploaded PDF can be chatted with, and clicking a citation opens
  the PDF at the cited page.
- Chat in one collection never cites a paper from another.
- An abstract-only paper is clearly marked and never presented as if its full
  text was read.

Start by proposing the file tree, then begin milestone 1. At the end, run a
smoke test and report everything you could not verify.
