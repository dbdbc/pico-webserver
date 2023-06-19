// TODO which of these are acutally required?

#![no_std]
#![no_main]
#![feature(type_alias_impl_trait)]
#![feature(async_fn_in_trait)]
#![allow(incomplete_features)]

pub mod async_framer;
pub mod webserver_error;

use defmt::{info, warn};
use embassy_net::tcp::{State, TcpSocket};
use embassy_time::{Duration, Timer};
use {defmt_rtt as _, panic_probe as _};

pub use crate::webserver_error::WebServerError;

// implement smoltcp::Socket again
// TODO contribute to embassy_net::tcp::TcpSocket?
pub fn is_active(socket: &TcpSocket<'_>) -> bool {
    match socket.state() {
        State::Closed => false,
        State::TimeWait => false,
        State::Listen => false,
        _ => true,
    }
}

// wait for the client to close the socket, checking every interval milliseconds
// if max_wait is exceeded, forcefully close the connection
pub async fn wait_for_close(socket: &mut TcpSocket<'_>, id: u8, interval: u64, max_wait: u64) {
    info!("id {} waiting for close, socket state {}", id, socket.state());

    let mut time = 0;
    let mut last_state = socket.state();
    while time < max_wait {
        if socket.state() != last_state {
            info!("id {} waiting for close, socket state {}", id, socket.state());
            last_state = socket.state();
        }
        match socket.state() {
            State::CloseWait => socket.close(),
            State::Closed => return,
            _ => (),
        }
        Timer::after(Duration::from_millis(interval)).await;
        time += interval;
    }
    warn!(
        "id {} aborting after waiting for {} millis for the client to send close request",
        id, max_wait
    );
    socket.abort();
}

pub async fn read_header<Res>(
    socket: &mut TcpSocket<'_>,
    read_buf: &mut [u8],
    id: u8,
    on_complete: impl FnOnce(httparse::Request<'_, '_>) -> Result<Res, WebServerError>,
) -> Result<(Res, usize), WebServerError> {
    info!(
        "id {} client connected at {}, local {}",
        id,
        socket.remote_endpoint(),
        socket.local_endpoint(),
    );

    let mut read_cursor = 0;
    // let mut read_buf = [0; 4000];

    while is_active(socket) {
        if socket.can_recv() {
            let mut headers = [httparse::EMPTY_HEADER; 32]; // it seems like 16 headers are not enough...
            let mut request = httparse::Request::new(&mut headers);

            let received_size = socket.read(&mut read_buf[read_cursor..]).await?;
            info!(
                "id {} received {} bytes, socket state {}",
                id,
                received_size,
                socket.state()
            );

            match request.parse(&read_buf[..read_cursor + received_size])? {
                httparse::Status::Complete(len) => {
                    // if we read exactly the right amount of bytes for the HTTP header then read_cursor would be 0
                    read_cursor += received_size - len;

                    info!(
                        "id {} initial request completed, socket state {}, read cursor is at {}",
                        id,
                        socket.state(),
                        read_cursor
                    );

                    return Ok((on_complete(request)?, read_cursor));
                }
                // keep reading while the HTTP header is incomplete
                httparse::Status::Partial => read_cursor += received_size,
            }
        }
        Timer::after(Duration::from_millis(10)).await;
    }
    warn!(
        "id {} socket reset before we received valid http request, read {} bytes",
        id, read_cursor
    );
    Err(WebServerError::TcpError(embassy_net::tcp::Error::ConnectionReset))
}
