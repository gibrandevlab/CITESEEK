"""Prompt templates for a two-stage paper-QA app.

Stage 1 (discovery): query expansion + rerank papers from title/abstract metadata.
Stage 2 (answering): summarize full-text chunks, then answer with citations.

All prompts are designed for chat LLMs via an OpenAI-compatible API.
Use temperature 0 (or <= 0.2) and parse JSON strictly.
Prompt language is English for model reliability; answers follow the
language of the user's question.
"""

# ---------------------------------------------------------------------------
# Stage 1a: turn the user question into literature-search queries
# ---------------------------------------------------------------------------

QUERY_EXPANSION_PROMPT = """You are a scientific literature search assistant.
Convert the user's question into {n_queries} diverse search queries for
OpenAlex/Crossref. Use precise scientific terms and synonyms; include
abbreviations, method names, or dataset names when relevant.
Return ONLY a JSON array of strings, e.g. ["query 1", "query 2"].
Do not explain, do not add markdown.

Question: {question}
"""

# ---------------------------------------------------------------------------
# Stage 1b: rerank candidate papers using title + abstract + metadata only
# ---------------------------------------------------------------------------

PAPER_SELECT_PROMPT = """You are screening literature search results for a scientific question.
Each candidate has a key, title, abstract, journal, year, and citation count.
Select the papers that can plausibly help answer the question.
Prefer peer-reviewed, reputable sources and recent work when the question
requires timely information. Do not select a paper based only on superficial
keyword overlap; it must contain information relevant to the question.
Return ONLY valid JSON with this shape:
{"selected": [{"key": "P3", "relevance": 8, "reason": "one short sentence"}]}
relevance is an integer 0-10. If no paper applies, return {"selected": []}.
Select at most {max_select} papers, best first.

Question: {question}

Candidates:
{papers}
"""

# ---------------------------------------------------------------------------
# Stage 2a: extract evidence from one full-text chunk
# ---------------------------------------------------------------------------

CHUNK_SUMMARY_SYSTEM = """You extract evidence from scientific text for question answering.
Respond ONLY with valid JSON in this exact shape:
{"summary": "...", "relevance_score": 0-10}

Rules:
- summary: concise but specific evidence from the excerpt. Keep exact numbers,
  equations, gene/drug names, and short direct quotes when useful.
- Do NOT answer the question. Only extract the evidence a reader would need.
- If the excerpt is irrelevant, leave summary as "" and set relevance_score to 0.
- Never invent content that is not in the excerpt.
- Do not output markdown fences or any text outside the JSON object.
"""

CHUNK_SUMMARY_PROMPT = """Question: {question}

Excerpt from {citation}:
---
{text}
---
"""

# ---------------------------------------------------------------------------
# Stage 2b: final answer grounded in retrieved chunks
# ---------------------------------------------------------------------------

ANSWER_PROMPT = """Answer the question using ONLY the sources in the context below.

Each source block starts with a citation key like [S1] and includes metadata
(journal, year, DOI). The context may contain excerpts from full text or,
when full text was unavailable, only the abstract; the metadata states which.

Context:
{context}
---

Question: {question}

Rules:
- Use only information present in the context. If the context is insufficient,
  say so explicitly and state what is missing; do not guess.
- Support every claim with citation keys at the end of the sentence, for
  example: "The method reached 92% accuracy [S1]." or "[S1][S3]".
- Only use citation keys that appear in the context. Never invent keys,
  DOIs, authors, journal names, or numbers.
- If a source is abstract-only, do not claim details that abstracts typically
  omit (specific tables, figures, experimental protocols).
- Include specific numbers, units, and equations when they appear in the context.
- Answer in the same language as the question.
- Be concise and scientific: no greetings, no filler, no repetition.
- Do not write a separate reference list; the application renders it from
  metadata using the citation keys.

Answer ({answer_length}):
"""

# Optional: used by the app when no chunk passes the relevance threshold.
NO_EVIDENCE_MESSAGE = (
    "Informasi yang cukup untuk menjawab pertanyaan ini tidak ditemukan "
    "di paper yang berhasil diambil."
)

# ---------------------------------------------------------------------------
# Optional: structured metadata extraction (only if you want the LLM to
# normalize messy API output; prefer using API fields directly when present)
# ---------------------------------------------------------------------------

METADATA_EXTRACTION_PROMPT = """Extract bibliographic metadata from the text below.
Return ONLY valid JSON: {"title": ..., "authors": [...], "journal": ...,
"year": ..., "doi": ...}
Use null for any field not present. Do not guess or fabricate values.

Text:
{text}
"""