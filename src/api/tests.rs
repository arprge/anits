use super::*;

#[test]
fn parses_full_library_response_with_null_fields_and_user_preferred() {
    let fixture = r#"{
      "data": {
        "MediaListCollection": {
          "hasNextChunk": false,
          "user": {
            "mediaListOptions": {
              "scoreFormat": "POINT_10_DECIMAL"
            }
          },
          "lists": [
            {
              "status": "CURRENT",
              "isCustomList": false,
              "entries": [
                {
                  "id": 9001,
                  "status": "CURRENT",
                  "progress": 12,
                  "score": 98,
                  "media": {
                    "id": 154587,
                    "title": {
                      "userPreferred": "Sousou no Frieren",
                      "english": "Frieren: Beyond Journey's End",
                      "romaji": "Sousou no Frieren"
                    },
                    "siteUrl": "https://anilist.co/anime/154587",
                    "episodes": 28,
                    "description": "After the party of heroes defeated the Demon King.<br><i>New journey.</i>",
                    "status": "FINISHED",
                    "averageScore": 91,
                    "genres": ["Adventure", "Drama", "Fantasy"],
                    "coverImage": { "extraLarge": "https://example.com/xl.jpg", "large": "https://example.com/large.jpg", "medium": "https://example.com/med.jpg" }
                  }
                },
                {
                  "id": 9002,
                  "status": "CURRENT",
                  "progress": 1,
                  "score": 0,
                  "media": {
                    "id": 21,
                    "title": { "userPreferred": null, "english": "One Piece", "romaji": "ONE PIECE" },
                    "siteUrl": null,
                    "episodes": null,
                    "description": null,
                    "status": "RELEASING",
                    "nextAiringEpisode": { "episode": 1125, "airingAt": 1732888800 },
                    "averageScore": null,
                    "genres": ["Action"],
                    "coverImage": null
                  }
                }
              ]
            }
          ]
        }
      }
    }"#;

    let envelope: GraphQlEnvelope<FullLibraryData> = serde_json::from_str(fixture).unwrap();
    let lib = build_library_collection(envelope.data.unwrap());

    assert_eq!(lib.score_format, Some(ScoreFormat::Point10Decimal));
    assert_eq!(lib.count_for(LibraryStatus::Watching), 2);
    let watching = lib.items_for(LibraryStatus::Watching);

    assert_eq!(watching[0].title, "Sousou no Frieren");
    assert_eq!(watching[0].next_airing, None);
    assert_eq!(
        watching[0].alt_title.as_deref(),
        Some("Frieren: Beyond Journey's End")
    );
    assert!(watching[0].matches_filter("beyond journey"));
    assert_eq!(watching[0].entry.score, ScoreRaw::new(98));
    assert_eq!(
        watching[0].description_text,
        "After the party of heroes defeated the Demon King.\nNew journey."
    );
    assert_eq!(
        watching[0].cover_url.as_deref(),
        Some("https://example.com/xl.jpg")
    );
    assert!(FULL_LIBRARY_QUERY.contains("extraLarge"));

    assert_eq!(watching[1].title, "One Piece");
    assert_eq!(
        watching[1].next_airing,
        NextAiringEpisode::new(1125, 1_732_888_800)
    );
    assert!(FULL_LIBRARY_QUERY.contains("nextAiringEpisode"));
    assert!(!FULL_LIBRARY_QUERY.contains("timeUntilAiring"));
    assert_eq!(watching[1].alt_title.as_deref(), Some("ONE PIECE"));
    assert_eq!(watching[1].episodes, None);
    assert_eq!(watching[1].entry.score, None);
    assert_eq!(watching[1].description_text, "No description available.");
}

#[test]
fn includes_custom_list_only_entries_and_deduplicates_across_chunks() {
    let chunk1 = r#"{
      "data": {
        "MediaListCollection": {
          "hasNextChunk": true,
          "lists": [
            {
              "status": "COMPLETED",
              "isCustomList": false,
              "entries": [
                {
                  "id": 100,
                  "status": "COMPLETED",
                  "progress": 24,
                  "score": 3,
                  "media": {
                    "id": 9253,
                    "title": { "userPreferred": "Steins;Gate", "english": "Steins;Gate", "romaji": "Steins;Gate" },
                    "siteUrl": null,
                    "episodes": 24,
                    "description": null,
                    "status": "FINISHED",
                    "averageScore": 90,
                    "genres": ["Sci-Fi"],
                    "coverImage": null
                  }
                }
              ]
            },
            {
              "status": null,
              "isCustomList": true,
              "entries": [
                {
                  "id": 100,
                  "status": "COMPLETED",
                  "progress": 24,
                  "score": 3,
                  "media": {
                    "id": 9253,
                    "title": { "userPreferred": "Steins;Gate", "english": null, "romaji": null },
                    "siteUrl": null,
                    "episodes": 24,
                    "description": null,
                    "status": "FINISHED",
                    "averageScore": 90,
                    "genres": [],
                    "coverImage": null
                  }
                },
                {
                  "id": 102,
                  "status": "PAUSED",
                  "progress": 6,
                  "score": 80,
                  "media": {
                    "id": 5114,
                    "title": { "userPreferred": "Fullmetal Alchemist: Brotherhood", "english": null, "romaji": null },
                    "siteUrl": null,
                    "episodes": 64,
                    "description": null,
                    "status": "FINISHED",
                    "averageScore": 90,
                    "genres": ["Action"],
                    "coverImage": null
                  }
                }
              ]
            }
          ]
        }
      }
    }"#;

    let chunk2 = r#"{
      "data": {
        "MediaListCollection": {
          "hasNextChunk": false,
          "lists": [
            {
              "status": "COMPLETED",
              "isCustomList": false,
              "entries": [
                {
                  "id": 100,
                  "status": "COMPLETED",
                  "progress": 24,
                  "score": 3,
                  "media": {
                    "id": 9253,
                    "title": { "userPreferred": "Steins;Gate", "english": null, "romaji": null },
                    "siteUrl": null,
                    "episodes": 24,
                    "description": null,
                    "status": "FINISHED",
                    "averageScore": 90,
                    "genres": [],
                    "coverImage": null
                  }
                },
                {
                  "id": 101,
                  "status": "PLANNING",
                  "progress": 0,
                  "score": 0,
                  "media": {
                    "id": 1,
                    "title": { "userPreferred": "Cowboy Bebop", "english": "Cowboy Bebop", "romaji": "Cowboy Bebop" },
                    "siteUrl": null,
                    "episodes": 26,
                    "description": null,
                    "status": "FINISHED",
                    "averageScore": 86,
                    "genres": ["Action"],
                    "coverImage": null
                  }
                }
              ]
            }
          ]
        }
      }
    }"#;

    let mut grouped: [Vec<AnimeItem>; 6] = Default::default();
    let mut seen = HashSet::new();
    let mut score_format = None;

    let env1: GraphQlEnvelope<FullLibraryData> = serde_json::from_str(chunk1).unwrap();
    assert!(merge_library_chunk(
        env1.data.unwrap(),
        MediaType::Anime,
        &mut grouped,
        &mut seen,
        &mut score_format
    ));

    let env2: GraphQlEnvelope<FullLibraryData> = serde_json::from_str(chunk2).unwrap();
    assert!(!merge_library_chunk(
        env2.data.unwrap(),
        MediaType::Anime,
        &mut grouped,
        &mut seen,
        &mut score_format
    ));

    let lib = LibraryCollection::from_array(grouped, score_format);
    assert_eq!(lib.score_format, None);
    assert_eq!(lib.total_count(), 3);
    assert_eq!(lib.count_for(LibraryStatus::Completed), 1);
    assert_eq!(lib.count_for(LibraryStatus::Paused), 1);
    assert_eq!(lib.count_for(LibraryStatus::Planning), 1);
}

#[test]
fn save_entry_variables_serialize_score_raw_correctly() {
    let media_id = MediaId(NonZeroU32::new(42).unwrap());

    let set_happy = serde_json::to_value(build_save_entry_vars(
        media_id,
        Some(LibraryStatus::Watching),
        Some(5),
        Some(ScoreUpdate::Set(ScoreRaw::new(85).unwrap())),
    ))
    .unwrap();
    assert_eq!(set_happy["mediaId"], 42);
    assert_eq!(set_happy["status"], "CURRENT");
    assert_eq!(set_happy["progress"], 5);
    assert_eq!(set_happy["scoreRaw"], 85);

    let cleared = serde_json::to_value(build_save_entry_vars(
        media_id,
        None,
        None,
        Some(ScoreUpdate::Clear),
    ))
    .unwrap();
    assert_eq!(cleared["scoreRaw"], 0);
    assert!(cleared.get("status").is_none());
    assert!(cleared.get("progress").is_none());

    let omitted =
        serde_json::to_value(build_save_entry_vars(media_id, None, Some(3), None)).unwrap();
    assert!(omitted.get("scoreRaw").is_none());
}

#[test]
fn parses_anilist_rate_limit_headers_and_retry_after() {
    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-limit", HeaderValue::from_static("30"));
    headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
    headers.insert("x-ratelimit-reset", HeaderValue::from_static("1700000045"));
    headers.insert("retry-after", HeaderValue::from_static("42"));

    let (info, retry) = parse_rate_limit_headers(&headers, 1_700_000_000);
    assert_eq!(info.limit, Some(30));
    assert_eq!(info.remaining, Some(0));
    assert_eq!(info.reset_at_unix, Some(1_700_000_045));
    assert_eq!(retry, Some(42));

    headers.remove("retry-after");
    let (_, computed_retry) = parse_rate_limit_headers(&headers, 1_700_000_000);
    assert_eq!(computed_retry, Some(45));
}

#[test]
fn deserializes_explicit_null_arrays_in_graphql_payload() {
    let fixture = r#"{
      "data": {
        "MediaListCollection": {
          "hasNextChunk": false,
          "lists": [
            {
              "status": "CURRENT",
              "isCustomList": false,
              "entries": [
                {
                  "id": 77,
                  "status": "CURRENT",
                  "progress": 0,
                  "score": 0,
                  "media": {
                    "id": 555,
                    "title": { "userPreferred": "Nullable Show", "english": null, "romaji": null },
                    "siteUrl": null,
                    "episodes": null,
                    "description": null,
                    "status": null,
                    "averageScore": null,
                    "genres": null,
                    "coverImage": null
                  }
                }
              ]
            },
            {
              "status": "PLANNING",
              "isCustomList": false,
              "entries": null
            }
          ]
        }
      },
      "errors": null
    }"#;

    let envelope: GraphQlEnvelope<FullLibraryData> = serde_json::from_str(fixture).unwrap();
    assert_eq!(envelope.errors.len(), 0);
    let lib = build_library_collection(envelope.data.unwrap());
    assert_eq!(lib.count_for(LibraryStatus::Watching), 1);
    assert_eq!(
        lib.items_for(LibraryStatus::Watching)[0].genres,
        [] as [String; 0]
    );
}

#[test]
fn transient_error_classification_only_matches_gateway_and_transport_errors() {
    for status in [502, 503, 504] {
        let err = AnilistError::HttpStatus {
            status,
            body: String::new(),
        };
        assert!(err.is_transient());
    }

    for status in [400, 404, 500] {
        let err = AnilistError::HttpStatus {
            status,
            body: String::new(),
        };
        assert!(!err.is_transient());
    }

    assert!(!AnilistError::Unauthorized.is_transient());
    assert!(
        !AnilistError::RateLimited {
            retry_after_secs: 30
        }
        .is_transient()
    );
    assert!(!AnilistError::GraphQl("boom".to_owned()).is_transient());
}

fn minimal_library_json(has_next_chunk: bool, id: u32, title: &str) -> String {
    format!(
        r#"{{"data":{{"MediaListCollection":{{"hasNextChunk":{has_next_chunk},"lists":[{{"status":"CURRENT","isCustomList":false,"entries":[{{"id":{id},"status":"CURRENT","progress":1,"score":0,"media":{{"id":{id},"title":{{"userPreferred":"{title}","english":null,"romaji":null}},"siteUrl":null,"episodes":12,"description":null,"status":"FINISHED","averageScore":80,"genres":[],"coverImage":null}}}}]}}]}}}}}}"#
    )
}

fn http_json_response(status_line: &str, extra_headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n{body}",
        body.len()
    )
}

fn drain_http_request(stream: &mut std::net::TcpStream) {
    use std::io::Read;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let mut buf = [0u8; 4096];
    let _ = stream.read(&mut buf);
}

enum MockReply {
    Drop,
    Json {
        status: &'static str,
        extra_headers: &'static str,
        body: String,
    },
}

impl MockReply {
    fn ok(body: impl Into<String>) -> Self {
        Self::Json {
            status: "200 OK",
            extra_headers: "",
            body: body.into(),
        }
    }

    fn status(status: &'static str, body: impl Into<String>) -> Self {
        Self::Json {
            status,
            extra_headers: "",
            body: body.into(),
        }
    }
}

struct MockServer {
    endpoint: String,
    requests: Arc<Mutex<Vec<String>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(replies: Vec<MockReply>) -> Self {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);

        let handle = std::thread::spawn(move || {
            for reply in replies {
                if let Ok((mut stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    captured
                        .lock()
                        .expect("lock requests")
                        .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                    match reply {
                        MockReply::Drop => drop(stream),
                        MockReply::Json {
                            status,
                            extra_headers,
                            body,
                        } => {
                            let resp = http_json_response(status, extra_headers, &body);
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                        },
                    }
                }
            }
        });

        Self {
            endpoint: format!("http://{addr}/graphql"),
            requests,
            handle: Some(handle),
        }
    }

    fn client(&self) -> AnilistClient {
        AnilistClient::with_endpoint(self.endpoint.clone()).expect("build test client")
    }

    fn finish(mut self) -> Vec<String> {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.requests.lock().expect("lock requests").clone()
    }
}

#[tokio::test]
async fn fetch_full_library_recovers_from_cold_start_connection_drop() {
    let server = MockServer::start(vec![
        MockReply::Drop,
        MockReply::ok(minimal_library_json(false, 101, "Cold Start Anime")),
    ]);

    let lib = server
        .client()
        .fetch_full_library("alice", None)
        .await
        .expect("should recover on retry after connection drop");

    assert_eq!(server.finish().len(), 2);
    assert_eq!(lib.total_count(), 1);
    assert_eq!(
        lib.items_for(LibraryStatus::Watching)[0].title,
        "Cold Start Anime"
    );
}

#[tokio::test]
async fn fetch_full_library_recovers_from_transient_503() {
    let server = MockServer::start(vec![
        MockReply::status("503 Service Unavailable", "temporarily unavailable"),
        MockReply::ok(minimal_library_json(false, 202, "Gateway Recovery")),
    ]);

    let lib = server
        .client()
        .fetch_full_library("alice", None)
        .await
        .expect("should recover on retry after 503");

    assert_eq!(server.finish().len(), 2);
    assert_eq!(lib.total_count(), 1);
    assert_eq!(
        lib.items_for(LibraryStatus::Watching)[0].title,
        "Gateway Recovery"
    );
}

#[tokio::test]
async fn rate_limited_response_is_not_retried_and_sets_local_backoff() {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let server_hits = Arc::clone(&hits);

    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            server_hits.fetch_add(1, Ordering::SeqCst);
            drain_http_request(&mut stream);
            let resp = http_json_response(
                "429 Too Many Requests",
                "Retry-After: 45\r\nX-RateLimit-Limit: 30\r\nX-RateLimit-Remaining: 0\r\n",
                r#"{"data":null,"errors":[{"message":"Too Many Requests."}]}"#,
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let err = client
        .fetch_full_library("alice", None)
        .await
        .expect_err("429 should not be retried");

    assert!(err.is_rate_limited());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(client.rate_limit_info().limit, Some(30));
    assert_eq!(client.rate_limit_info().remaining, Some(0));

    // Subsequent request is blocked locally without hitting the network.
    let blocked = client
        .fetch_full_library("alice", None)
        .await
        .expect_err("backoff should block immediately");
    assert!(blocked.is_rate_limited());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let _ = server.join();
}

#[tokio::test]
async fn multi_chunk_fetch_paces_requests_and_merges_chunks() {
    use std::io::Write;
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let chunk1 = minimal_library_json(true, 1, "Chunk One");
    let chunk2 = minimal_library_json(false, 2, "Chunk Two");

    let server = std::thread::spawn(move || {
        for body in [chunk1, chunk2] {
            if let Ok((mut stream, _)) = listener.accept() {
                drain_http_request(&mut stream);
                let resp = http_json_response("200 OK", "", &body);
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let started = Instant::now();
    let lib = client
        .fetch_full_library("alice", None)
        .await
        .expect("multi-chunk fetch succeeds");
    let elapsed = started.elapsed();

    assert_eq!(lib.total_count(), 2);
    assert!(
        elapsed >= CHUNK_PACE_DELAY,
        "expected >= {CHUNK_PACE_DELAY:?} pacing between chunks, got {elapsed:?}"
    );
    let _ = server.join();
}

#[tokio::test]
async fn fetch_full_library_for_manga_sends_type_and_maps_chapters() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let manga_body = r#"{
        "data": {
            "MediaListCollection": {
                "hasNextChunk": false,
                "user": { "mediaListOptions": { "scoreFormat": "POINT_10_DECIMAL" } },
                "lists": [{
                    "status": "CURRENT",
                    "isCustomList": false,
                    "entries": [{
                        "id": 9001,
                        "status": "CURRENT",
                        "progress": 120,
                        "score": 9.5,
                        "media": {
                            "id": 30002,
                            "title": { "userPreferred": "Berserk", "english": "Berserk", "romaji": "Berserk" },
                            "siteUrl": "https://anilist.co/manga/30002",
                            "episodes": null,
                            "chapters": 376,
                            "description": "Guts.",
                            "status": "RELEASING",
                            "nextAiringEpisode": { "episode": 99, "airingAt": 1700000000 },
                            "averageScore": 94,
                            "genres": ["Action", "Fantasy"],
                            "coverImage": { "extraLarge": null, "large": null, "medium": null }
                        }
                    }]
                }]
            }
        }
    }"#;

    let (req_tx, req_rx) = std::sync::mpsc::channel::<String>();
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = req_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let resp = http_json_response("200 OK", "", manga_body);
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let lib = client
        .fetch_full_library_for("alice", None, MediaType::Manga)
        .await
        .expect("manga fetch succeeds");

    let raw_req = req_rx.recv().expect("received request");
    assert!(raw_req.contains("\"type\":\"MANGA\""));

    let item = lib.get(MediaId(NonZeroU32::new(30002).unwrap())).unwrap();
    assert_eq!(item.title, "Berserk");
    assert_eq!(item.episodes, Some(376));
    assert_eq!(item.entry.progress, 120);
    assert_eq!(item.next_airing, None);
    let _ = server.join();
}

#[tokio::test]
async fn save_notes_sends_notes_variable_and_normalizes_empty_response() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let (req_tx, req_rx) = std::sync::mpsc::channel::<String>();

    let server = std::thread::spawn(move || {
        for resp_notes in [r#""Great arc!""#, r#""""#] {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let _ = req_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let body = format!(
                    r#"{{"data":{{"SaveMediaListEntry":{{"id":1,"status":"CURRENT","progress":5,"score":9.0,"notes":{resp_notes}}}}}}}"#
                );
                let resp = http_json_response("200 OK", "", &body);
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let saved = client
        .save_notes(
            "tok",
            MediaId(NonZeroU32::new(42).unwrap()),
            Some("Great arc!".to_owned()),
        )
        .await
        .expect("save notes succeeds");
    assert_eq!(saved.as_deref(), Some("Great arc!"));
    let req1 = req_rx.recv().unwrap();
    assert!(req1.contains("\"notes\":\"Great arc!\""));

    let cleared = client
        .save_notes("tok", MediaId(NonZeroU32::new(42).unwrap()), None)
        .await
        .expect("clear notes succeeds");
    assert_eq!(cleared, None);
    let req2 = req_rx.recv().unwrap();
    assert!(req2.contains("\"notes\":\"\""));
    let _ = server.join();
}

#[tokio::test]
async fn fetch_seasonal_anime_paginates_and_deduplicates() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let (req_tx, req_rx) = std::sync::mpsc::channel::<String>();

    let page1 = r#"{
      "data": {
        "Page": {
          "pageInfo": { "hasNextPage": true },
          "media": [
            {
              "id": 201,
              "type": "ANIME",
              "format": "TV",
              "season": "FALL",
              "seasonYear": 2026,
              "title": { "userPreferred": "Seasonal One", "english": null, "romaji": "Seasonal One" },
              "siteUrl": "https://anilist.co/anime/201",
              "episodes": 12,
              "chapters": null,
              "description": "<b>Great</b> show.",
              "status": "RELEASING",
              "nextAiringEpisode": { "episode": 4, "airingAt": 1796500000 },
              "averageScore": 84,
              "popularity": 50000,
              "genres": ["Action", "Fantasy"],
              "studios": { "nodes": [{ "name": "Madhouse" }] },
              "coverImage": { "extraLarge": "https://example.com/201-xl.jpg", "large": "https://example.com/201.jpg", "medium": null }
            }
          ]
        }
      }
    }"#;
    let page2 = r#"{
      "data": {
        "Page": {
          "pageInfo": { "hasNextPage": false },
          "media": [
            {
              "id": 201,
              "type": "ANIME",
              "format": "TV",
              "season": "FALL",
              "seasonYear": 2026,
              "title": { "userPreferred": "Seasonal One", "english": null, "romaji": "Seasonal One" },
              "siteUrl": null,
              "episodes": 12,
              "chapters": null,
              "description": null,
              "status": "RELEASING",
              "nextAiringEpisode": null,
              "averageScore": 84,
              "popularity": 50000,
              "genres": [],
              "coverImage": null
            },
            {
              "id": 202,
              "type": "ANIME",
              "format": "MOVIE",
              "season": "FALL",
              "seasonYear": 2026,
              "title": { "userPreferred": "Seasonal Two", "english": "S2", "romaji": null },
              "siteUrl": "https://anilist.co/anime/202",
              "episodes": 1,
              "chapters": null,
              "description": null,
              "status": "FINISHED",
              "nextAiringEpisode": null,
              "averageScore": null,
              "popularity": 12000,
              "genres": null,
              "coverImage": { "extraLarge": null, "large": "https://example.com/202.jpg", "medium": null }
            }
          ]
        }
      }
    }"#;

    let server = std::thread::spawn(move || {
        for body in [page1, page2] {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let _ = req_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let resp = http_json_response("200 OK", "", body);
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let items = client
        .fetch_seasonal_anime(AnimeSeason::Fall, 2026, None)
        .await
        .expect("seasonal fetch succeeds");

    let req1 = req_rx.recv().unwrap();
    assert!(req1.contains("\"season\":\"FALL\""));
    assert!(req1.contains("\"seasonYear\":2026"));

    assert_eq!(items.len(), 2);
    assert_eq!(items[0].title, "Seasonal One");
    assert_eq!(items[0].description_text, "Great show.");
    assert_eq!(items[0].studio.as_deref(), Some("Madhouse"));
    assert_eq!(
        items[0].cover_url.as_deref(),
        Some("https://example.com/201.jpg"),
        "browse queries should prefer lighter large covers"
    );
    assert_eq!(items[1].title, "Seasonal Two");
    assert_eq!(items[1].format.as_deref(), Some("MOVIE"));
    let _ = server.join();
}

#[tokio::test]
async fn search_media_handles_anime_and_manga_and_empty_query() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let (req_tx, req_rx) = std::sync::mpsc::channel::<String>();

    let manga_resp = r#"{
      "data": {
        "Page": {
          "pageInfo": { "hasNextPage": false },
          "media": [
            {
              "id": 30002,
              "type": "MANGA",
              "format": "MANGA",
              "season": null,
              "seasonYear": null,
              "title": { "userPreferred": "Berserk", "english": "Berserk", "romaji": "Berserk" },
              "siteUrl": "https://anilist.co/manga/30002",
              "episodes": null,
              "chapters": 376,
              "description": "The Black Swordsman.",
              "status": "RELEASING",
              "nextAiringEpisode": null,
              "averageScore": 94,
              "popularity": 200000,
              "genres": ["Action", "Drama"],
              "coverImage": {
                "extraLarge": "https://example.com/xl.jpg",
                "large": "https://example.com/large.jpg",
                "medium": "https://example.com/med.jpg"
              }
            }
          ]
        }
      }
    }"#;

    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = req_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let resp = http_json_response("200 OK", "", manga_resp);
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let empty = client
        .search_media("   ", MediaType::Anime, None)
        .await
        .unwrap();
    assert_eq!(empty, []);

    let results = client
        .search_media("Berserk", MediaType::Manga, None)
        .await
        .expect("search succeeds");
    let raw_req = req_rx.recv().unwrap();
    assert!(raw_req.contains("\"search\":\"Berserk\""));
    assert!(raw_req.contains("\"type\":\"MANGA\""));

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].media_type, MediaType::Manga);
    assert_eq!(results[0].episodes, Some(376));
    assert_eq!(results[0].average_score, Some(94));
    assert_eq!(
        results[0].cover_url.as_deref(),
        Some("https://example.com/large.jpg"),
        "search_media should share large cover URLs with Browse Grid for Details modal"
    );
    let _ = server.join();
}

#[tokio::test]
async fn fetch_browse_anime_decodes_all_five_sections_in_single_request() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let (req_tx, req_rx) = std::sync::mpsc::channel::<String>();

    let browse_resp = r#"{
      "data": {
        "trending": {
          "media": [{
            "id": 101,
            "type": "ANIME",
            "format": "TV",
            "season": "FALL",
            "seasonYear": 2026,
            "title": { "userPreferred": "Trending Anime", "english": null, "romaji": null },
            "siteUrl": "https://anilist.co/anime/101",
            "episodes": 24,
            "description": "Trending hit.",
            "status": "RELEASING",
            "nextAiringEpisode": null,
            "averageScore": 89,
            "popularity": 100000,
            "genres": ["Action"],
            "coverImage": null
          }]
        },
        "season": {
          "media": [{
            "id": 102,
            "type": "ANIME",
            "format": "TV",
            "season": "FALL",
            "seasonYear": 2026,
            "title": { "userPreferred": "This Season Anime", "english": null, "romaji": null },
            "siteUrl": null,
            "episodes": 12,
            "description": null,
            "status": "RELEASING",
            "nextAiringEpisode": null,
            "averageScore": 82,
            "popularity": 75000,
            "genres": ["Drama"],
            "coverImage": null
          }]
        },
        "nextSeason": {
          "media": [{
            "id": 103,
            "type": "ANIME",
            "format": "TV",
            "season": "WINTER",
            "seasonYear": 2027,
            "title": { "userPreferred": "Next Season Anime", "english": null, "romaji": null },
            "siteUrl": null,
            "episodes": null,
            "description": null,
            "status": "NOT_YET_RELEASED",
            "nextAiringEpisode": null,
            "averageScore": null,
            "popularity": 50000,
            "genres": ["Fantasy"],
            "coverImage": null
          }]
        },
        "popular": {
          "media": [{
            "id": 104,
            "type": "ANIME",
            "format": "TV",
            "season": "SPRING",
            "seasonYear": 2020,
            "title": { "userPreferred": "Popular Anime", "english": null, "romaji": null },
            "siteUrl": null,
            "episodes": 64,
            "description": null,
            "status": "FINISHED",
            "nextAiringEpisode": null,
            "averageScore": 91,
            "popularity": 500000,
            "genres": ["Adventure"],
            "coverImage": null
          }]
        },
        "top": {
          "media": [{
            "id": 105,
            "type": "ANIME",
            "format": "MOVIE",
            "season": "SUMMER",
            "seasonYear": 2016,
            "title": { "userPreferred": "Top Rated Anime", "english": null, "romaji": null },
            "siteUrl": null,
            "episodes": 1,
            "description": null,
            "status": "FINISHED",
            "nextAiringEpisode": null,
            "averageScore": 95,
            "popularity": 400000,
            "genres": ["Sci-Fi"],
            "coverImage": null
          }]
        }
      }
    }"#;

    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = req_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let resp = http_json_response("200 OK", "", browse_resp);
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let bundle = client
        .fetch_browse_anime(AnimeSeason::Fall, 2026, AnimeSeason::Winter, 2027, None)
        .await
        .expect("browse anime succeeds");

    let raw_req = req_rx.recv().unwrap();
    assert!(raw_req.contains("\"season\":\"FALL\""));
    assert!(raw_req.contains("\"nextSeason\":\"WINTER\""));
    assert!(raw_req.contains("\"nextYear\":2027"));

    assert_eq!(bundle.bundle.trending[0].title, "Trending Anime");
    assert_eq!(bundle.bundle.this_season[0].title, "This Season Anime");
    assert_eq!(bundle.bundle.next_season[0].title, "Next Season Anime");
    assert_eq!(bundle.bundle.popular[0].title, "Popular Anime");
    assert_eq!(bundle.bundle.top_rated[0].title, "Top Rated Anime");
    let _ = server.join();
}

#[tokio::test]
async fn fetch_browse_manga_decodes_three_sections() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");

    let browse_resp = r#"{
      "data": {
        "trending": {
          "media": [{
            "id": 201,
            "type": "MANGA",
            "format": "MANGA",
            "seasonYear": 2024,
            "title": { "userPreferred": "Trending Manga", "english": null, "romaji": null },
            "siteUrl": "https://anilist.co/manga/201",
            "chapters": 120,
            "description": "Hit manga.",
            "status": "RELEASING",
            "averageScore": 88,
            "popularity": 95000,
            "genres": ["Action"],
            "coverImage": null
          }]
        },
        "popular": {
          "media": [{
            "id": 202,
            "type": "MANGA",
            "format": "MANGA",
            "seasonYear": 1997,
            "title": { "userPreferred": "One Piece", "english": null, "romaji": null },
            "siteUrl": null,
            "chapters": 1130,
            "description": null,
            "status": "RELEASING",
            "averageScore": 92,
            "popularity": 450000,
            "genres": ["Adventure"],
            "coverImage": null
          }]
        },
        "top": {
          "media": [{
            "id": 203,
            "type": "MANGA",
            "format": "MANGA",
            "seasonYear": 1989,
            "title": { "userPreferred": "Berserk", "english": null, "romaji": null },
            "siteUrl": null,
            "chapters": 376,
            "description": null,
            "status": "RELEASING",
            "averageScore": 94,
            "popularity": 300000,
            "genres": ["Drama"],
            "coverImage": null
          }]
        }
      }
    }"#;

    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = http_json_response("200 OK", "", browse_resp);
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let bundle = client
        .fetch_browse_manga(None)
        .await
        .expect("browse manga succeeds");

    assert_eq!(bundle.bundle.trending[0].media_type, MediaType::Manga);
    assert_eq!(bundle.bundle.trending[0].episodes, Some(120));
    assert_eq!(bundle.bundle.this_season, []);
    assert_eq!(bundle.bundle.next_season, []);
    assert_eq!(bundle.bundle.popular[0].title, "One Piece");
    assert_eq!(bundle.bundle.top_rated[0].title, "Berserk");
    let _ = server.join();
}

#[tokio::test]
async fn fetch_browse_page_decodes_items_and_page_info() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use crate::domain::{BrowsePageInfo, BrowseSection};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let (req_tx, req_rx) = std::sync::mpsc::channel::<String>();

    let page_resp = r#"{
      "data": {
        "Page": {
          "pageInfo": {"currentPage": 2, "lastPage": 4, "total": 90, "hasNextPage": true},
          "media": [{
            "id": 201,
            "type": "ANIME",
            "format": "TV",
            "season": "FALL",
            "seasonYear": 2026,
            "title": { "userPreferred": "Second Page Hit", "english": null, "romaji": null },
            "siteUrl": null,
            "episodes": 12,
            "description": null,
            "status": "RELEASING",
            "nextAiringEpisode": null,
            "averageScore": 81,
            "popularity": 123,
            "genres": [],
            "coverImage": null
          }]
        }
      }
    }"#;

    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = req_tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let resp = http_json_response("200 OK", "", page_resp);
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let client = AnilistClient::with_endpoint(format!("http://{addr}/graphql")).unwrap();
    let page = client
        .fetch_browse_page(
            MediaType::Anime,
            BrowseSection::ThisSeason,
            AnimeSeason::Fall,
            2026,
            std::num::NonZeroU32::new(2).unwrap(),
            None,
        )
        .await
        .expect("browse page succeeds");

    let raw_req = req_rx.recv().unwrap();
    assert!(raw_req.contains("\"page\":2"), "request: {raw_req}");
    assert!(raw_req.contains("\"perPage\":25"), "request: {raw_req}");
    assert!(
        raw_req.contains("\"season\":\"FALL\""),
        "request: {raw_req}"
    );
    assert!(raw_req.contains("POPULARITY_DESC"), "request: {raw_req}");

    assert_eq!(page.items[0].title, "Second Page Hit");
    assert_eq!(
        page.info,
        BrowsePageInfo {
            current_page: 2,
            last_page: Some(4),
            total: Some(90),
            has_next_page: true,
        }
    );
    let _ = server.join();
}

#[tokio::test]
async fn http_400_invalid_token_maps_to_unauthorized() {
    let server = MockServer::start(vec![MockReply::status(
        "400 Bad Request",
        r#"{"data":null,"errors":[{"message":"Invalid token","status":400}]}"#,
    )]);

    let err = server
        .client()
        .fetch_viewer_name("bad-token")
        .await
        .expect_err("invalid token must fail");
    assert!(matches!(err, AnilistError::Unauthorized));
    assert!(err.is_auth_error());
    assert_eq!(server.finish().len(), 1);
}

#[tokio::test]
async fn http_400_non_auth_graphql_error_maps_to_graphql_error() {
    let server = MockServer::start(vec![MockReply::status(
        "400 Bad Request",
        r#"{"data":null,"errors":[{"message":"Validation error","status":400}]}"#,
    )]);

    let err = server
        .client()
        .fetch_viewer_name("some-token")
        .await
        .expect_err("validation error must fail");
    assert!(matches!(err, AnilistError::GraphQl(ref msg) if msg == "Validation error"));
    assert!(!err.is_auth_error());
    assert_eq!(server.finish().len(), 1);
}

#[tokio::test]
async fn http_403_and_400_validation_graphql_errors_surface_clean_messages() {
    let server = MockServer::start(vec![
        MockReply::status(
            "403 Forbidden",
            r#"{"errors":[{"message":"The AniList API has been temporarily disabled.","status":403}],"data":null}"#,
        ),
        MockReply::status(
            "400 Bad Request",
            r#"{"errors":[{"message":"validation","status":400,"validation":{"score":["The score may not be greater than 100."]}}],"data":null}"#,
        ),
    ]);
    let client = server.client();

    let err_403 = client
        .fetch_viewer_name("tok")
        .await
        .expect_err("403 GraphQL error");
    assert!(
        matches!(err_403, AnilistError::GraphQl(ref msg) if msg.contains("temporarily disabled"))
    );

    let err_400 = client
        .fetch_viewer_name("tok")
        .await
        .expect_err("400 validation error");
    assert!(
        matches!(err_400, AnilistError::GraphQl(ref msg) if msg.contains("The score may not be greater than 100."))
    );

    assert_eq!(server.finish().len(), 2);
}

#[tokio::test]
async fn transport_failure_resets_http_pool_and_recovers_on_subsequent_retry() {
    let ok_manga_body = r#"{
      "data": {
        "trending": { "media": [] },
        "popular": { "media": [] },
        "top": { "media": [] }
      }
    }"#;
    // First call drops both initial attempt + automatic retry (simulating internet outage);
    // subsequent manual retry succeeds on a fresh HTTP client pool.
    let server = MockServer::start(vec![
        MockReply::Drop,
        MockReply::Drop,
        MockReply::ok(ok_manga_body),
    ]);
    let client = server.client();
    assert_eq!(client.http_generation(), 0);

    let err = client
        .fetch_browse_manga(None)
        .await
        .expect_err("simulated outage must fail");
    assert!(matches!(err, AnilistError::Http(_)));
    // Each failed send must reset the underlying HTTP pool so stale sockets cannot persist.
    assert!(
        client.http_generation() >= 2,
        "expected pool reset on transport failures, got generation {}",
        client.http_generation()
    );
    // Error formatting should surface the underlying transport cause, not just the wrapper.
    let msg = err.to_string();
    assert!(
        msg.contains('(') && msg.contains("error sending request"),
        "expected root cause in HTTP error message, got: {msg}"
    );

    // Manual retry after connectivity returns succeeds cleanly on the reset pool.
    let bundle = client
        .fetch_browse_manga(None)
        .await
        .expect("subsequent retry after outage must recover");
    assert_eq!(bundle.bundle.trending, []);
    assert_eq!(server.finish().len(), 3);
}

#[tokio::test]
async fn fetch_browse_page_omits_unused_season_variables_for_non_seasonal_sections() {
    let page_body = r#"{
      "data": {
        "Page": {
          "pageInfo": { "currentPage": 2, "lastPage": 200, "total": 5000, "hasNextPage": true },
          "media": []
        }
      }
    }"#;
    let server = MockServer::start(vec![MockReply::ok(page_body), MockReply::ok(page_body)]);
    let client = server.client();

    client
        .fetch_browse_page(
            MediaType::Anime,
            BrowseSection::Trending,
            AnimeSeason::Spring,
            2026,
            NonZeroU32::new(2).unwrap(),
            None,
        )
        .await
        .expect("trending page fetch");

    client
        .fetch_browse_page(
            MediaType::Anime,
            BrowseSection::ThisSeason,
            AnimeSeason::Spring,
            2026,
            NonZeroU32::new(2).unwrap(),
            None,
        )
        .await
        .expect("seasonal page fetch");

    let recorded = server.finish();
    assert_eq!(recorded.len(), 2);
    assert!(!recorded[0].contains("$season"));
    assert!(!recorded[0].contains("$seasonYear"));
    assert!(recorded[1].contains("$season: MediaSeason!"));
    assert!(recorded[1].contains("$seasonYear: Int!"));
}
