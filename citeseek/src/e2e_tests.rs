// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::str::FromStr;

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use serde_json::{Value, json};
use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::AppState;
use crate::chat::{ChatRequest, ChatResponse, ChatTurn, run_chat_job};
use crate::collections::{self, UploadFields};
use crate::config::Config;
use crate::ingestion::{PageChunk, PdfConverter};
use crate::models::Filters;
use crate::search::{SearchRequest, SearchResponse, run_search_job};
use crate::store;

struct E2eLlmResponder;

impl Respond for E2eLlmResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let combined = body["messages"]
            .as_array()
            .map(|messages| {
                messages
                    .iter()
                    .filter_map(|message| message["content"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let content = if combined.contains("diverse search queries") {
            r#"["kafein memori kerja"]"#.to_string()
        } else if combined.contains("screening literature") {
            r#"{"selected":[{"key":"P1","relevance":9,"reason":"relevan"}]}"#.to_string()
        } else if combined.contains("standalone research question") {
            "Bagaimana dosis kafein memengaruhi memori kerja?".to_string()
        } else if combined.contains("extract evidence") {
            r#"{"summary":"Kafein meningkatkan memori kerja.","relevance_score":9}"#.to_string()
        } else if combined.contains("Answer the question using ONLY") {
            "Kafein meningkatkan memori kerja [S1].".to_string()
        } else {
            "{}".to_string()
        };
        ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"content": content}}]
        }))
    }
}

struct E2eEmbedResponder;

impl Respond for E2eEmbedResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let count = body["input"].as_array().map(|input| input.len()).unwrap_or(0);
        let data: Vec<Value> = (0..count)
            .map(|index| json!({"index": index, "embedding": [1.0, 0.0, 0.0]}))
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({"data": data}))
    }
}

async fn test_pool() -> Option<sqlx::MySqlPool> {
    let read = |key: &str| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let url = read("DATABASE_URL").or_else(|| {
        dotenvy::dotenv().ok();
        read("DATABASE_URL")
    })?;
    let options = MySqlConnectOptions::from_str(&url)
        .ok()?
        .database("citeseek_test");
    let pool = MySqlPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .ok()?;
    for statement in crate::db::SCHEMA {
        sqlx::raw_sql(*statement).execute(&pool).await.ok()?;
    }
    Some(pool)
}

#[tokio::test]
async fn mocked_end_to_end_search_save_upload_chat_and_quote() {
    let Some(pool) = test_pool().await else {
        eprintln!("tes end-to-end dilewati: DATABASE_URL belum diisi");
        return;
    };
    let server = MockServer::start().await;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let search_paper_id = format!("https://openalex.org/W{suffix}");
    let search_pdf_url = format!("{}/search.pdf", server.uri());
    let works = json!({
        "results": [{
            "id": search_paper_id,
            "doi": format!("https://doi.org/10.9999/{suffix}"),
            "title": "Kafein dan memori kerja",
            "publication_year": 2025,
            "authorships": [{"author": {"display_name": "Penulis Uji"}}],
            "primary_location": {"source": {"display_name": "Jurnal Uji"}},
            "best_oa_location": {"pdf_url": search_pdf_url},
            "abstract_inverted_index": {"Abstrak": [0], "uji": [1]},
            "cited_by_count": 3,
            "type": "article"
        }]
    });
    Mock::given(method("GET"))
        .and(path("/works"))
        .respond_with(ResponseTemplate::new(200).set_body_json(works))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/search.pdf"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"%PDF-1.7\nmock"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(E2eLlmResponder)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(E2eEmbedResponder)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_string_lossy().to_string();
    let config = Config::from_lookup(|key| match key {
        "LLM_BASE_URL" => Some(format!("{}/v1", server.uri())),
        "LLM_API_KEY" => Some("test-key".to_string()),
        "LLM_MODEL" => Some("test-model".to_string()),
        "EMBED_BASE_URL" => Some(format!("{}/v1", server.uri())),
        "EMBED_API_KEY" => Some("test-key".to_string()),
        "EMBED_MODEL" => Some("test-model".to_string()),
        "CONTACT_EMAIL" => Some("test@example.com".to_string()),
        "OPENALEX_BASE_URL" => Some(server.uri()),
        "CROSSREF_BASE_URL" => Some(server.uri()),
        "SEMANTIC_SCHOLAR_BASE_URL" => Some(server.uri()),
        "ARXIV_BASE_URL" => Some(server.uri()),
        "PUBMED_BASE_URL" => Some(server.uri()),
        "EUROPE_PMC_BASE_URL" => Some(server.uri()),
        "DOAJ_BASE_URL" => Some(server.uri()),
        "DATA_DIR" => Some(data_dir.clone()),
        _ => None,
    });
    let mut state = AppState::from_config(config, pool.clone()).unwrap();
    state.converter = PdfConverter::mock(vec![PageChunk {
        page: 1,
        markdown: "Kafein meningkatkan memori kerja pada partisipan. ".repeat(30),
    }]);

    let question = "Apakah kafein meningkatkan memori kerja?";
    let search_job_id = store::create_job(&pool, "search").await.unwrap();
    run_search_job(
        state.clone(),
        search_job_id.clone(),
        SearchRequest {
            question: question.to_string(),
            filters: Filters::default(),
            answer_length: None,
            rerun: false,
        },
    )
    .await;
    let search_job = store::get_job(&pool, &search_job_id).await.unwrap().unwrap();
    assert_eq!(search_job.status, crate::models::JobStatus::Done, "job: {search_job:?}");
    let search_result: SearchResponse =
        serde_json::from_str(search_job.result_json.as_deref().unwrap()).unwrap();
    assert_eq!(search_result.papers.len(), 1);
    let searched_paper = search_result.papers[0].clone();
    assert_eq!(searched_paper.id.as_deref(), Some(search_paper_id.as_str()));

    let collection_a = collections::create_collection(&pool, &format!("Topik {suffix}"))
        .await
        .unwrap();
    let saved = collections::save_paper_to_collection(&state, &collection_a.id, searched_paper)
        .await
        .unwrap();
    assert_eq!(saved.id.as_deref(), Some(search_paper_id.as_str()));

    let collection_b = collections::create_collection(&pool, &format!("Lain {suffix}"))
        .await
        .unwrap();
    let uploaded = collections::upload_pdf_to_collection(
        &state,
        &collection_b.id,
        UploadFields {
            title: Some("Paper unggahan lain".to_string()),
            authors: Some(vec!["Penulis B".to_string()]),
            year: Some(2024),
            ..Default::default()
        },
        b"%PDF-1.7\nunggahan-b",
    )
    .await
    .unwrap();
    let uploaded_id = uploaded.paper.id.clone().unwrap();

    let papers_a = collections::list_collection_papers(&pool, &collection_a.id)
        .await
        .unwrap();
    assert_eq!(papers_a.len(), 1);
    assert_eq!(papers_a[0].id.as_deref(), Some(search_paper_id.as_str()));
    let papers_b = collections::list_collection_papers(&pool, &collection_b.id)
        .await
        .unwrap();
    assert_eq!(papers_b.len(), 1);
    assert_eq!(papers_b[0].id.as_deref(), Some(uploaded_id.as_str()));

    let chat_job_id = store::create_job(&pool, "chat").await.unwrap();
    run_chat_job(
        state.clone(),
        chat_job_id.clone(),
        ChatRequest {
            collection_id: collection_a.id.clone(),
            message: question.to_string(),
            history: Vec::new(),
            answer_length: None,
            rerun: false,
        },
    )
    .await;
    let chat_job = store::get_job(&pool, &chat_job_id).await.unwrap().unwrap();
    assert_eq!(chat_job.status, crate::models::JobStatus::Done, "job: {chat_job:?}");
    let chat_result: ChatResponse =
        serde_json::from_str(chat_job.result_json.as_deref().unwrap()).unwrap();
    assert_eq!(chat_result.standalone_question, question);
    assert!(
        chat_result.answer.contains("[S1, hal. 1]"),
        "{}",
        chat_result.answer
    );
    assert_eq!(chat_result.sources.len(), 1);
    assert_eq!(
        chat_result.sources[0].paper.id.as_deref(),
        Some(search_paper_id.as_str())
    );
    assert!(
        !chat_result
            .sources
            .iter()
            .any(|group| group.paper.id.as_deref() == Some(uploaded_id.as_str())),
        "jawaban chat tidak boleh mengutip paper dari koleksi lain"
    );
    let citation = &chat_result.sources[0].citations[0];
    assert_eq!(citation.page, Some(1));
    assert!(citation.text.contains("Kafein meningkatkan memori kerja"));
    assert!(!citation.is_abstract);

    let followup_job_id = store::create_job(&pool, "chat").await.unwrap();
    run_chat_job(
        state.clone(),
        followup_job_id.clone(),
        ChatRequest {
            collection_id: collection_b.id.clone(),
            message: "Bagaimana dengan dosisnya?".to_string(),
            history: vec![ChatTurn {
                question: "Apa isi paper ini?".to_string(),
                answer: "Paper membahas memori kerja.".to_string(),
            }],
            answer_length: None,
            rerun: false,
        },
    )
    .await;
    let followup_job = store::get_job(&pool, &followup_job_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        followup_job.status,
        crate::models::JobStatus::Done,
        "job: {followup_job:?}"
    );
    let followup: ChatResponse =
        serde_json::from_str(followup_job.result_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        followup.standalone_question,
        "Bagaimana dosis kafein memengaruhi memori kerja?"
    );
    assert_eq!(followup.sources.len(), 1);
    assert_eq!(
        followup.sources[0].paper.id.as_deref(),
        Some(uploaded_id.as_str())
    );

    let pdf_response = crate::api::get_paper_pdf(
        State(state.clone()),
        Path(search_paper_id.clone()),
    )
    .await
    .unwrap();
    assert_eq!(pdf_response.status(), StatusCode::OK);
    assert_eq!(
        pdf_response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/pdf")
    );

    for job_id in [&search_job_id, &chat_job_id, &followup_job_id] {
        sqlx::query("DELETE FROM jobs WHERE id = ?")
            .bind(job_id)
            .execute(&pool)
            .await
            .unwrap();
    }
    for collection_id in [&collection_a.id, &collection_b.id] {
        sqlx::query("DELETE FROM collections WHERE id = ?")
            .bind(collection_id)
            .execute(&pool)
            .await
            .unwrap();
    }
    for paper_id in [&search_paper_id, &uploaded_id] {
        sqlx::query("DELETE FROM papers WHERE id = ?")
            .bind(paper_id)
            .execute(&pool)
            .await
            .unwrap();
    }
    pool.close().await;
}
