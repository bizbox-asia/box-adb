//! End-to-end host path: mock agent → RemoteClient → UiMirror → published shm.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use box_client::{RemoteClient, UiUpdate};
use box_proto::{
    ControlMsg, BoxLensDelta, BoxLensNode, BoxLensSnapshot, encode_box_lens_delta, encode_box_lens_snapshot,
};
use box_ui::mirror::{UiMirror, read_published};

fn read_msg(stream: &mut TcpStream) -> ControlMsg {
    let mut hdr = [0u8; 8];
    stream.read_exact(&mut hdr).unwrap();
    let len = u32::from_be_bytes(hdr[4..8].try_into().unwrap()) as usize;
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).unwrap();
    let mut frame = hdr.to_vec();
    frame.extend_from_slice(&body);
    ControlMsg::decode_frame(&frame).unwrap()
}

fn write_msg(stream: &mut TcpStream, msg: &ControlMsg) {
    stream.write_all(&msg.encode_frame().unwrap()).unwrap();
}

fn node(text: &str) -> BoxLensNode {
    BoxLensNode {
        text: text.to_owned(),
        enabled: true,
        visible: true,
        ..BoxLensNode::default()
    }
}

fn texts(snapshot: &BoxLensSnapshot) -> Vec<String> {
    snapshot.nodes.iter().map(|n| n.text.clone()).collect()
}

#[test]
fn agent_delta_and_resync_update_the_mirror_end_to_end() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(read_msg(&mut stream), ControlMsg::GetUiDelta { base_seq: 1 });
        let delta = BoxLensDelta {
            base_seq: 1,
            seq: 2,
            activity: Some(Some("pkg/.Main".to_owned())),
            active_package: None,
            windows: None,
            prefix: 1,
            suffix: 0,
            old_count: 1,
            new_count: 2,
            nodes: vec![node("b")],
        };
        write_msg(&mut stream, &ControlMsg::UiDelta(encode_box_lens_delta(&delta).unwrap()));

        // The agent cannot produce a delta for an old base: it answers with a
        // full snapshot so the host can resync.
        assert_eq!(read_msg(&mut stream), ControlMsg::GetUiDelta { base_seq: 99 });
        let snapshot = BoxLensSnapshot {
            active_package: Some("pkg".to_owned()),
            activity: Some("pkg/.Other".to_owned()),
            windows: Vec::new(),
            nodes: vec![node("fresh")],
        };
        write_msg(
            &mut stream,
            &ControlMsg::UiSnapshot(encode_box_lens_snapshot(&snapshot).unwrap()),
        );
    });

    let mut client = RemoteClient::connect(addr).unwrap();
    let mut mirror = UiMirror::new("E2E");
    mirror
        .install(
            1,
            BoxLensSnapshot {
                nodes: vec![node("a")],
                ..BoxLensSnapshot::default()
            },
        )
        .unwrap();

    let UiUpdate::Delta(delta) = client.get_ui_delta(1).unwrap() else {
        panic!("expected a delta reply");
    };
    mirror.apply(&delta).unwrap();
    assert_eq!(mirror.seq(), 2);
    assert_eq!(texts(mirror.snapshot().unwrap()), ["a", "b"]);
    assert_eq!(
        mirror.snapshot().unwrap().activity.as_deref(),
        Some("pkg/.Main")
    );

    let UiUpdate::Snapshot(snapshot) = client.get_ui_delta(99).unwrap() else {
        panic!("expected a snapshot reply");
    };
    mirror.install(99, snapshot).unwrap();
    assert_eq!(mirror.seq(), 99);
    assert_eq!(texts(mirror.snapshot().unwrap()), ["fresh"]);
    assert_eq!(
        mirror.snapshot().unwrap().active_package.as_deref(),
        Some("pkg")
    );
    server.join().unwrap();
}

#[test]
fn published_mirror_roundtrips_through_the_shm_file() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "box-ui-e2e-{}-{stamp:x}.bin",
        std::process::id()
    ));
    let mut mirror = UiMirror::new("E2E-SHM");
    mirror
        .install(
            7,
            BoxLensSnapshot {
                active_package: Some("pkg".to_owned()),
                nodes: vec![node("a"), node("b")],
                ..BoxLensSnapshot::default()
            },
        )
        .unwrap();
    assert!(mirror.publish_to(&path).unwrap());
    let (seq, snapshot) = read_published(&path).unwrap();
    assert_eq!(seq, 7);
    assert_eq!(texts(&snapshot), ["a", "b"]);
    assert_eq!(snapshot.active_package.as_deref(), Some("pkg"));
    let _ = std::fs::remove_file(path);
}

/// Live agent check: `adb forward tcp:<port> localabstract:box_adb_<id>_ctrl`
/// then `BOX_TEST_AGENT_ADDR=127.0.0.1:<port> cargo test -p box-client --test ui_delta_e2e live -- --ignored`.
#[test]
#[ignore = "needs BOX_TEST_AGENT_ADDR pointing at a forwarded live agent"]
fn live_agent_eventually_answers_with_a_delta() {
    let Ok(addr) = std::env::var("BOX_TEST_AGENT_ADDR") else {
        return;
    };
    let mut client = RemoteClient::connect(addr).unwrap();
    let full = client.get_box_lens_snapshot(false).unwrap();
    let mut base = 1;
    let mut saw_delta = false;
    for _ in 0..3 {
        match client.get_ui_delta(base).unwrap() {
            UiUpdate::Delta(delta) => {
                assert_eq!(delta.base_seq, base);
                assert!(delta.seq > base);
                saw_delta = true;
                break;
            }
            UiUpdate::Snapshot(_) => base += 1,
        }
    }
    assert!(saw_delta, "agent never produced a delta");
    assert!(!full.nodes.is_empty(), "live agent returned no nodes");
}
