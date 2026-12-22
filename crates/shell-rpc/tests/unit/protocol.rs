use super::*;

#[test]
fn a_diagnostic_never_echoes_more_than_a_few_kib_of_client_text() {
    let long = "é".repeat(100_000);
    let error = parse_params::<ExecParams>(serde_json::json!({ long.clone(): 1 })).unwrap_err();
    assert!(
        error.message.len() <= MAX_MESSAGE + 4,
        "{}",
        error.message.len()
    );
    assert!(error.message.ends_with('…'));
    assert_eq!(diag(Code::RpcParse, "short").message, "short");
}

fn line(event: &RpcEvent) -> Vec<u8> {
    serde_json::to_vec(event).unwrap()
}

#[test]
fn only_a_response_or_a_completed_event_answers_a_request() {
    let id = serde_json::json!(7);
    let completed = line(&RpcEvent::Completed {
        id: Some(&id),
        exit_code: Status::OK,
        duration_ms: 1,
        mutated_files_manifest: Vec::new(),
        read_files_manifest: Vec::new(),
        landlock_status: LandlockStatus::default(),
        truncated: false,
        spill_uri: None,
    });
    assert_eq!(answer_id(&completed), Some(Some(id.clone())));
    let chunk = line(&RpcEvent::StreamChunk {
        id: Some(&id),
        records: None,
        compact: None,
        stdout: Some("completed".into()),
        stderr: None,
    });
    let spawned = line(&RpcEvent::ProcessSpawned {
        id: Some(&id),
        pid: 1,
        argv: Vec::new(),
        cwd: String::new(),
    });
    let blocked = line(&RpcEvent::PolicyBlocked {
        id: Some(&id),
        reason: "no".into(),
        command: "x".into(),
    });
    let matched = line(&RpcEvent::RuleTriggered {
        id: Some(&id),
        rule: "r".into(),
        matched_line: "m".into(),
    });
    for event in [chunk, spawned, blocked, matched] {
        assert_eq!(
            answer_id(&event),
            None,
            "{}",
            String::from_utf8_lossy(&event)
        );
    }
    let ok = serde_json::to_vec(&RpcResponse::Ok {
        id: Some(&id),
        result: serde_json::json!({}),
    })
    .unwrap();
    let failed = serde_json::to_vec(&RpcResponse::Err {
        id: None,
        error: diag(Code::RpcParse, "bad"),
    })
    .unwrap();
    assert_eq!(answer_id(&ok), Some(Some(id)));
    assert_eq!(answer_id(&failed), Some(None));
}

#[test]
fn line_id_extracts_ids_for_every_worker_line_shape_and_rejects_garbage() {
    let id = serde_json::json!("req-7");
    let events = [
        line(&RpcEvent::Completed {
            id: Some(&id),
            exit_code: Status::OK,
            duration_ms: 1,
            mutated_files_manifest: Vec::new(),
            read_files_manifest: Vec::new(),
            landlock_status: LandlockStatus::default(),
            truncated: false,
            spill_uri: None,
        }),
        line(&RpcEvent::StreamChunk {
            id: Some(&id),
            records: None,
            compact: None,
            stdout: Some("hi".into()),
            stderr: None,
        }),
        line(&RpcEvent::ProcessSpawned {
            id: Some(&id),
            pid: 42,
            argv: Vec::new(),
            cwd: String::new(),
        }),
        line(&RpcEvent::PolicyBlocked {
            id: Some(&id),
            reason: "no".into(),
            command: "x".into(),
        }),
        line(&RpcEvent::RuleTriggered {
            id: Some(&id),
            rule: "r".into(),
            matched_line: "m".into(),
        }),
        serde_json::to_vec(&RpcResponse::Ok {
            id: Some(&id),
            result: serde_json::json!({}),
        })
        .unwrap(),
        serde_json::to_vec(&RpcResponse::Err {
            id: Some(&id),
            error: diag(Code::RpcParse, "bad"),
        })
        .unwrap(),
    ];
    for bytes in events {
        assert_eq!(
            line_id(&bytes),
            Some(Some(id.clone())),
            "{}",
            String::from_utf8_lossy(&bytes)
        );
    }
    let idless = [
        line(&RpcEvent::Completed {
            id: None,
            exit_code: Status::OK,
            duration_ms: 1,
            mutated_files_manifest: Vec::new(),
            read_files_manifest: Vec::new(),
            landlock_status: LandlockStatus::default(),
            truncated: false,
            spill_uri: None,
        }),
        line(&RpcEvent::StreamChunk {
            id: None,
            records: None,
            compact: None,
            stdout: Some("hi".into()),
            stderr: None,
        }),
        line(&RpcEvent::ProcessSpawned {
            id: None,
            pid: 42,
            argv: Vec::new(),
            cwd: String::new(),
        }),
        line(&RpcEvent::PolicyBlocked {
            id: None,
            reason: "no".into(),
            command: "x".into(),
        }),
        line(&RpcEvent::RuleTriggered {
            id: None,
            rule: "r".into(),
            matched_line: "m".into(),
        }),
        serde_json::to_vec(&RpcResponse::Ok {
            id: None,
            result: serde_json::json!({}),
        })
        .unwrap(),
        serde_json::to_vec(&RpcResponse::Err {
            id: None,
            error: diag(Code::RpcParse, "bad"),
        })
        .unwrap(),
        br#"{"id":null,"result":{}}"#.to_vec(),
    ];
    for bytes in idless {
        assert_eq!(
            line_id(&bytes),
            Some(None),
            "{}",
            String::from_utf8_lossy(&bytes)
        );
    }
    let bad = [
        br#" {"id":1,"result":{}}"#.as_slice(),
        br#"not json"#.as_slice(),
        br#"{"event":"unknown","id":1}"#.as_slice(),
        br#"{"event":"stream_chunk","foo":1,"id":"B"}"#.as_slice(),
        br#"{"foo":1,"id":"B","result":{}}"#.as_slice(),
        br#"{"id":broken,"result":{}}"#.as_slice(),
    ];
    for bytes in bad {
        assert_eq!(line_id(bytes), None, "{}", String::from_utf8_lossy(bytes));
    }
}
