#![forbid(unsafe_code)]

use futures_util::{SinkExt, StreamExt};
use tokio::io::duplex;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::protocol::frame::Frame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};

#[tokio::test(flavor = "current_thread")]
async fn fragmented_and_coalesced_text_reaches_the_driver_boundary_as_complete_messages() {
    let (client_io, server_io) = duplex(4 * 1024);
    let mut client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
    let mut server = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;

    client
        .send(Message::Frame(Frame::message(
            br#"{"type":"Con"#.to_vec(),
            OpCode::Data(Data::Text),
            false,
        )))
        .await
        .unwrap();
    client
        .send(Message::Frame(Frame::message(
            br#"nected","request_id":"fragmented","sequence_id":0}"#.to_vec(),
            OpCode::Data(Data::Continue),
            true,
        )))
        .await
        .unwrap();
    let fragmented = server.next().await.unwrap().unwrap();
    assert_eq!(
        fragmented.into_text().unwrap(),
        r#"{"type":"Connected","request_id":"fragmented","sequence_id":0}"#
    );

    client
        .feed(Message::Text(r#"{"type":"Welcome"}"#.into()))
        .await
        .unwrap();
    client
        .feed(Message::Text(r#"{"type":"SettingsApplied"}"#.into()))
        .await
        .unwrap();
    client.flush().await.unwrap();
    assert_eq!(
        server.next().await.unwrap().unwrap().into_text().unwrap(),
        r#"{"type":"Welcome"}"#
    );
    assert_eq!(
        server.next().await.unwrap().unwrap().into_text().unwrap(),
        r#"{"type":"SettingsApplied"}"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn transport_loss_is_visible_to_the_serialized_adapter_loop() {
    let (client_io, server_io) = duplex(1024);
    let client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
    let mut server = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
    drop(client);
    assert!(server.next().await.unwrap().is_err());
}
