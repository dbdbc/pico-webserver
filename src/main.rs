#![no_std]
#![no_main]
#![feature(type_alias_impl_trait)]
#![feature(async_fn_in_trait)]
#![allow(incomplete_features)]

mod async_framer;
pub mod webserver_error;

use core::sync::atomic::{AtomicBool, Ordering};

use cyw43_pio::PioSpi;
use defmt::{info, unwrap, warn};
use embassy_executor::Spawner;
use embassy_net::tcp::{State, TcpSocket};
use embassy_net::{Config, Stack, StackResources};
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::{DMA_CH0, PIN_23, PIN_25, PIO0};
use embassy_rp::pio::Pio;
use embassy_time::{Duration, Timer};
use embedded_io::asynch::Write;
use embedded_websocket::{WebSocketContext, WebSocketSendMessageType, WebSocketServer};
use heapless::String;
use static_cell::make_static;
use {defmt_rtt as _, panic_probe as _};

use crate::async_framer::{AsyncFramer, ReadResult};
use crate::webserver_error::WebServerError;

#[embassy_executor::task]
async fn wifi_task(
    runner: cyw43::Runner<'static, Output<'static, PIN_23>, PioSpi<'static, PIN_25, PIO0, 0, DMA_CH0>>,
) -> ! {
    runner.run().await
}

#[embassy_executor::task]
async fn net_task(stack: &'static Stack<cyw43::NetDriver<'static>>) -> ! {
    stack.run().await
}

struct SharedState {
    led: AtomicBool,
    button: AtomicBool,
}

struct ClientState {
    led: bool,
    button: bool,
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    info!("Hello World!");

    let p = embassy_rp::init(Default::default());

    let fw = include_bytes!("../extern/embassy/cyw43-firmware/43439A0.bin");
    let clm = include_bytes!("../extern/embassy/cyw43-firmware/43439A0_clm.bin");

    // To make flashing faster for development, you may want to flash the firmwares independently
    // at hardcoded addresses, instead of baking them into the program with `include_bytes!`:
    //     probe-rs-cli download 43439A0.bin --format bin --chip RP2040 --base-address 0x10100000
    //     probe-rs-cli download 43439A0_clm.bin --format bin --chip RP2040 --base-address 0x10140000
    //let fw = unsafe { core::slice::from_raw_parts(0x10100000 as *const u8, 224190) };
    //let clm = unsafe { core::slice::from_raw_parts(0x10140000 as *const u8, 4752) };

    let pwr = Output::new(p.PIN_23, Level::Low);
    let cs = Output::new(p.PIN_25, Level::High);
    let mut pio = Pio::new(p.PIO0);
    let spi = PioSpi::new(&mut pio.common, pio.sm0, pio.irq0, cs, p.PIN_24, p.PIN_29, p.DMA_CH0);

    let state = make_static!(cyw43::State::new());
    let (net_device, mut control, runner) = cyw43::new(state, pwr, spi, fw).await;
    unwrap!(spawner.spawn(wifi_task(runner)));

    control.init(clm).await;
    control
        .set_power_management(cyw43::PowerManagementMode::PowerSave)
        .await;

    let config = Config::dhcpv4(Default::default());
    //let config = embassy_net::Config::ipv4_static(embassy_net::StaticConfigV4 {
    //    address: Ipv4Cidr::new(Ipv4Address::new(192, 168, 69, 2), 24),
    //    dns_servers: Vec::new(),
    //    gateway: Some(Ipv4Address::new(192, 168, 69, 1)),
    //});

    // Generate random seed
    let seed = 0x0123_4567_89ab_cdef; // chosen by fair dice roll. guarenteed to be random.

    // Init network stack
    let stack = &*make_static!(Stack::new(
        net_device,
        config,
        make_static!(StackResources::<5>::new()),
        seed
    ));

    // uses the first socket of the stack, I guess
    unwrap!(spawner.spawn(net_task(stack)));

    loop {
        //control.join_open(env!("WIFI_NETWORK")).await;
        match control.join_wpa2(env!("WIFI_NETWORK"), env!("WIFI_PASSWORD")).await {
            Ok(_) => {
                info!("successfully joined {}", env!("WIFI_NETWORK"));
                break;
            }
            Err(err) => {
                info!("join failed with status={}", err.status);
            }
        }
    }

    let shared_state: &SharedState = &*make_static!(SharedState {
        led: AtomicBool::new(false),
        button: AtomicBool::new(false)
    });

    // And now we can use it!
    // supports 3 connections at the same time
    for id in 0..4 {
        unwrap!(spawner.spawn(webserver(stack, shared_state, id)));
    }

    let button = Input::new(p.PIN_28, Pull::Up);

    handle_state(button, control, &shared_state).await;
}

async fn handle_state(
    button: Input<'_, embassy_rp::peripherals::PIN_28>,
    mut control: cyw43::Control<'_>,
    shared_state: &SharedState,
) -> ! {
    loop {
        // read
        shared_state.button.store(button.is_high(), Ordering::Relaxed);

        // write
        control.gpio_set(0, shared_state.led.load(Ordering::Relaxed)).await;
    }
}

// arguments are:
// socket to write to
// raw byte array to format
// escape character to be replaced
// format arguments
macro_rules! format_write {
    ( $socket:expr,$raw:expr,$esc:expr,$( $x:expr ),* ) => {
        {
            let mut i = 0;
            let mut i_write = 0;
            $(
                loop {
                    if $raw[i] == $esc {
                        $socket.write_all(&$raw[i_write..i]).await?;
                        $socket.write_all($x).await?;
                        i += 1;
                        i_write = i;
                        break;
                    }
                    i += 1;
                }
            )*
            $socket.write_all(&$raw[i_write..$raw.len()]).await?;
        }
    };
}

#[embassy_executor::task(pool_size = 4)]
async fn webserver(stack: &'static Stack<cyw43::NetDriver<'static>>, state: &'static SharedState, id: u8) -> ! {
    let mut rx_buffer = [0; 4096];
    let mut tx_buffer = [0; 4096];

    let mut socket = TcpSocket::new(stack, &mut rx_buffer, &mut tx_buffer);
    socket.set_timeout(Some(Duration::from_secs(10)));
    // TODO keep alive

    loop {
        // force socket to reset before beginning next loop
        if socket.state() != State::Closed {
            warn!("id {} forcibly closing socket from state {}", id, socket.state());
            socket.abort();
        }

        info!("id {} Listening for TCP at port 1234 ...", id);
        if let Err(err) = socket.accept(1234).await {
            warn!("id {} accept failed: {}", id, err);
            socket.abort();
            continue;
        }

        if let Err(err) = handle_client(&mut socket, state, id).await {
            warn!("id {} connection failed: {}", id, err);
            socket.abort();
            continue;
        }
    }
}

async fn handle_client(socket: &mut TcpSocket<'_>, state: &'static SharedState, id: u8) -> Result<(), WebServerError> {
    let mut read_buf = [0; 4000];
    let (request, read_cursor) = read_header(socket, &mut read_buf, id, |request: httparse::Request<'_, '_>| {
        analyse_request(request, id)
    })
    .await?;

    match request {
        HttpRequest::WebSocket(websocket_context) => {
            handle_websocket(state, socket, &mut read_buf, read_cursor, websocket_context, id).await?;
        }
        HttpRequest::Root => {
            send_page(socket).await?;
        }
        HttpRequest::Invalid => {
            send_404(socket).await?;
        }
    }

    // return only when socket is in state Closed
    wait_for_close(socket, id, 100).await;
    Ok(())
}

fn analyse_request(request: httparse::Request<'_, '_>, id: u8) -> Result<HttpRequest, WebServerError> {
    let headers = request.headers.iter().map(|f| (f.name, f.value));
    let context = embedded_websocket::read_http_header(headers)?;
    info!(
        "id {} request is websocket: {}, path {}",
        id,
        context.is_some(),
        request.path
    );

    match (context, request.path) {
        (Some(websocket_context), Some("/chat")) => {
            return Ok(HttpRequest::WebSocket(websocket_context));
        }
        (None, Some("/")) => {
            return Ok(HttpRequest::Root);
        }
        (_, unknown_path) => {
            warn!("id {} received unknown path: {:?}", id, unknown_path);
            return Ok(HttpRequest::Invalid);
        }
    }
}

async fn wait_for_close(socket: &mut TcpSocket<'_>, id: u8, interval: u64) {
    // if you want to limit the time waiting for the client to sent a close, set a socket timeout
    loop {
        info!("id {} waiting for close, socket state {}", id, socket.state());
        match socket.state() {
            State::CloseWait => socket.close(),
            State::Closed => return,
            _ => (),
        }
        Timer::after(Duration::from_millis(interval as u64)).await;
    }
}

// implement smoltcp::Socket again
// TODO add to embassy_net::tc(p::TcpSocket?
fn is_active(socket: &TcpSocket<'_>) -> bool {
    match socket.state() {
        State::Closed => false,
        State::TimeWait => false,
        State::Listen => false,
        _ => true,
    }
}

enum HttpRequest {
    WebSocket(WebSocketContext),
    Root,
    Invalid,
}

async fn read_header<Res>(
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

            let received_size = 0;
            // let received_size = socket.read(&mut read_buf[read_cursor..]).await?;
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

                    // let headers = request.headers.iter().map(|f| (f.name, f.value));
                    // let context = embedded_websocket::read_http_header(headers)?;
                    // info!(
                    //     "id {} request is websocket: {}, path {}",
                    //     id,
                    //     context.is_some(),
                    //     request.path
                    // );

                    // match (context, request.path) {
                    //     (Some(websocket_context), Some("/chat")) => {
                    //         return Ok((HttpRequest::WebSocket(websocket_context), read_cursor));
                    //     }
                    //     (None, Some("/")) => {
                    //         return Ok((HttpRequest::Root, read_cursor));
                    //     }
                    //     (_, unknown_path) => {
                    //         warn!("id {} received unknown path: {:?}", id, unknown_path);
                    //         return Ok((HttpRequest::Invalid, read_cursor));
                    //     }
                    // }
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

async fn send_page(socket: &mut TcpSocket<'_>) -> Result<(), WebServerError> {
    format_write!(
        socket,
        HEADER_OK.as_bytes(),
        b'%',
        String::<5>::from(HTML.len() as u32).as_bytes()
    );
    socket.write_all(&HTML).await?;
    Ok(())
}

async fn send_404(socket: &mut TcpSocket<'_>) -> Result<(), WebServerError> {
    format_write!(
        socket,
        HEADER_404.as_bytes(),
        b'%',
        String::<5>::from(HTML404.len() as u32).as_bytes()
    );
    socket.write_all(&HTML404).await?;
    Ok(())
}

async fn handle_websocket(
    state: &'static SharedState,
    socket: &mut TcpSocket<'_>,
    read_buf: &mut [u8],
    mut read_cursor: usize,
    websocket_context: WebSocketContext,
    id: u8,
) -> Result<(), WebServerError> {
    // this is a websocket upgrade HTTP request
    let mut write_buf = [0; 4000];
    let mut frame_buf = [0; 4000];
    let mut websocket = WebSocketServer::new_server();
    let mut framer = AsyncFramer::new(read_buf, &mut read_cursor, &mut write_buf, &mut websocket);

    info!("id {} starting websocket", id);
    // complete the opening handshake with the client
    framer.accept(socket, &websocket_context).await?;
    info!("id {} websocket connection accepted", id);

    // initialize with the same default values as in webpage
    let mut client_state = ClientState {
        led: false,
        button: false,
    };

    // websocket communication loop
    // in case a reset closes the connection without a proper handshake, we have to exit the loop
    // this can e.g. be caused by a timeout
    while is_active(socket) {
        // read
        if socket.can_recv() {
            let msg_result = framer.read(socket, &mut frame_buf, id).await;
            match msg_result {
                Ok(msg_result) => match msg_result {
                    ReadResult::Text(text) => {
                        info!("id {} received websocket text: {}", id, text);
                        if text == "led_on" {
                            state.led.store(true, Ordering::Relaxed);
                        } else if text == "led_off" {
                            state.led.store(false, Ordering::Relaxed);
                        }

                        // echo
                        framer
                            .write(socket, WebSocketSendMessageType::Text, false, b"Echo: ")
                            .await?;
                        framer
                            .write(socket, WebSocketSendMessageType::Text, true, text.as_bytes())
                            .await?;
                    }

                    ReadResult::Binary(_) => {
                        info!("id {} received websocket binary", id);
                        break; // TODO
                    }
                    ReadResult::Closed => {
                        info!("id {} received websocket close", id);
                        break;
                    }
                    ReadResult::Pong(_) => {
                        info!("id {} received websocket pong", id);
                        break; // TODO don't
                    }
                },
                Err(err) => {
                    warn!("id {} error reading websocket message {}", id, err);
                    break;
                }
            }
        }

        // get internal data
        let server_state = ClientState {
            led: state.led.load(Ordering::Relaxed),
            button: state.button.load(Ordering::Relaxed),
        };

        // write update data to client
        if server_state.led && !client_state.led {
            framer
                .write(socket, WebSocketSendMessageType::Text, true, b"led_on")
                .await?;
        } else if !server_state.led && client_state.led {
            framer
                .write(socket, WebSocketSendMessageType::Text, true, b"led_off")
                .await?;
        }

        if server_state.button && !client_state.button {
            framer
                .write(socket, WebSocketSendMessageType::Text, true, b"button_on")
                .await?;
        } else if !server_state.button && client_state.button {
            framer
                .write(socket, WebSocketSendMessageType::Text, true, b"button_off")
                .await?;
        }

        // end of loop, update stuff for next cycle and allow other tasks to run
        client_state = server_state;
        Timer::after(Duration::from_millis(1000)).await;

        // TODO some messages can get dropped, to test set large timer value
    }
    info!("id {} websocket connection closed, socket state {}", id, socket.state());
    Ok(())
}

const HTML: &[u8] = include_bytes!("../assets/webpage.html");
const HTML404: &[u8] = include_bytes!("../assets/404.html");
const HEADER_OK: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Length: %\r\nConnection: close\r\n\r\n";
const HEADER_404: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: %\r\nConnection: close\r\n\r\n";
