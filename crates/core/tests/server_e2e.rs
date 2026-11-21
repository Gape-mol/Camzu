//! Prueba de extremo a extremo del servidor con un stream H.264 real.
//! Generado con: ffmpeg -f lavfi -i testsrc2=size=128x96:rate=30 -t 1
//!   -c:v libx264 -preset ultrafast -g 15 -pix_fmt yuv420p -f h264 test.h264

use std::{net::SocketAddr, time::Duration};

use camzu_core::{
    protocol::{
        Bye, CAP_CONTROL, CAP_RESUME, Hello, Message, Payload, TOKEN_LEN, VideoConfig, ack, bye,
        read_message, write_message,
    },
    server::{Server, ServerConfig, ServerEvent},
};
use tokio::{net::TcpStream, sync::mpsc, time::timeout};

const SAMPLE: &[u8] = include_bytes!("data/test.h264");

/// Divide un stream Annex-B en NAL units (sin start code).
fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else if i + 4 < data.len()
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1
        {
            starts.push(i + 4);
            i += 4;
        } else {
            i += 1;
        }
    }
    starts.windows(2).map(|w| &data[w[0]..w[1]]).collect()
}

fn with_start_code(nal: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1];
    out.extend_from_slice(nal);
    out
}

#[tokio::test]
async fn server_decodes_h264_to_rgba() {
    let token = [0x42u8; TOKEN_LEN];
    let (frames_tx, mut frames_rx) = mpsc::channel(1);
    let (events_tx, mut events_rx) = mpsc::channel(16);
    let server = tokio::spawn(
        Server::new(ServerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            token,
            device_name: "test".into(),
        })
        .run(frames_tx, events_tx),
    );

    let addr: SocketAddr = loop {
        let event = timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("timeout esperando Listening")
            .expect("canal de eventos cerrado");
        if let ServerEvent::Listening(addr) = event {
            break addr;
        }
    };

    let mut stream = TcpStream::connect(addr)
        .await
        .expect("conectar al servidor");
    let hello = Message::new(Payload::Hello(Hello {
        auth_method: 0,
        token,
        session_id: 0,
        min_version: 0,
        max_version: 0,
        capabilities: CAP_CONTROL | CAP_RESUME,
        name: "test".into(),
    }))
    .with_seq(0);
    write_message(&mut stream, &hello)
        .await
        .expect("enviar Hello");

    let mut buf = Vec::new();
    let ack = timeout(Duration::from_secs(2), read_message(&mut stream, &mut buf))
        .await
        .expect("timeout esperando HelloAck")
        .expect("leer HelloAck");
    match ack.payload {
        Payload::HelloAck(a) => assert_eq!(a.status, ack::OK, "hello rechazado: {}", a.msg),
        _ => panic!("se esperaba HelloAck"),
    }

    let nals = split_annex_b(SAMPLE);
    let sps = nals
        .iter()
        .find(|n| n[0] & 0x1f == 7)
        .map(|n| n.to_vec())
        .expect("SPS");
    let pps = nals
        .iter()
        .find(|n| n[0] & 0x1f == 8)
        .map(|n| n.to_vec())
        .expect("PPS");

    let mut seq = 1u32;
    let config = Message::new(Payload::VideoConfig(VideoConfig {
        codec: 1,
        width: 128,
        height: 96,
        fps_num: 30,
        fps_den: 1,
        bitrate_bps: 500_000,
        rotation_deg: 0,
        sps: sps.clone(),
        pps: pps.clone(),
    }))
    .with_seq(seq);
    write_message(&mut stream, &config)
        .await
        .expect("enviar VideoConfig");

    for nal in nals {
        let nal_type = nal[0] & 0x1f;
        if nal_type == 7 || nal_type == 8 {
            continue; // ya van en el keyframe
        }
        seq += 1;
        let is_idr = nal_type == 5;
        let mut payload = Vec::new();
        if is_idr {
            payload.extend(with_start_code(&sps));
            payload.extend(with_start_code(&pps));
        }
        payload.extend(with_start_code(nal));
        let flags = if is_idr { 0x03 } else { 0 };
        let frame_msg = Message::new(Payload::VideoFrame(payload))
            .with_seq(seq)
            .with_flags(flags)
            .with_timestamp(seq as u64 * 33_333);
        write_message(&mut stream, &frame_msg)
            .await
            .expect("enviar VideoFrame");
    }

    let frame = timeout(Duration::from_secs(5), frames_rx.recv())
        .await
        .expect("timeout esperando frame decodificado")
        .expect("canal de frames cerrado");
    assert_eq!(frame.width, 128);
    assert_eq!(frame.height, 96);
    assert_eq!(frame.data.len(), 128 * 96 * 4);
    assert!(
        frame.data.iter().any(|b| *b != 0),
        "frame completamente negro"
    );

    let bye = Message::new(Payload::Bye(Bye {
        reason: bye::NORMAL,
        msg: "fin".into(),
    }));
    let _ = write_message(&mut stream, &bye).await;
    server.abort();
}
