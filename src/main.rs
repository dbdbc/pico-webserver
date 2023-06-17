#![no_std]
#![no_main]
#![feature(type_alias_impl_trait)]
#![feature(async_fn_in_trait)]
#![allow(incomplete_features)]

use core::str::from_utf8;
use core::sync::atomic::{AtomicBool, Ordering};

use cyw43_pio::PioSpi;
use defmt::*;
use embassy_executor::Spawner;
use embassy_net::tcp::{Error, TcpSocket};
use embassy_net::{Config, Stack, StackResources};
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::{DMA_CH0, PIN_23, PIN_25, PIO0};
use embassy_rp::pio::Pio;
use embassy_time::Duration;
use heapless::String;
use static_cell::make_static;
use {defmt_rtt as _, panic_probe as _};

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
        make_static!(StackResources::<4>::new()),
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
    for _ in 0..3 {
        unwrap!(spawner.spawn(webserver(stack, &shared_state)));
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

#[embassy_executor::task(pool_size = 3)]
async fn webserver(stack: &'static Stack<cyw43::NetDriver<'static>>, shared_state: &'static SharedState) -> ! {
    let mut rx_buffer = [0; 4096];
    let mut tx_buffer = [0; 4096];

    loop {
        let mut socket = TcpSocket::new(stack, &mut rx_buffer, &mut tx_buffer);
        socket.set_timeout(Some(Duration::from_secs(100)));

        info!("Listening on TCP:1234...");

        if let Err(e) = socket.accept(1234).await {
            warn!("accept error: {:?}", e);
            continue;
        }

        info!("Received connection from {:?}", socket.remote_endpoint());

        if let Err(e) = handle_connection(socket, &shared_state).await {
            warn!("connection failed: {:?}", e);
            continue;
        }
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
                        $socket.write(&$raw[i_write..i]).await?;
                        $socket.write($x).await?;
                        i += 1;
                        i_write = i;
                        break;
                    }
                    i += 1;
                }
            )*
            $socket.write(&$raw[i_write..$raw.len()]).await?;
        }
    };
}

async fn handle_connection(mut socket: TcpSocket<'_>, shared_state: &SharedState) -> Result<(), Error> {
    let mut buffer = [0; 1024];
    let length = socket.read(&mut buffer).await?;

    let on_string = b"GET /on HTTP/1.1";
    let off_string = b"GET /off HTTP/1.1";

    if length >= on_string.len() && on_string[..] == buffer[..on_string.len()] {
        shared_state.led.store(true, Ordering::Relaxed);
        info!("led on");
    } else if length >= off_string.len() && off_string[..] == buffer[..off_string.len()] {
        shared_state.led.store(false, Ordering::Relaxed);
        info!("led off");
    } else {
        info!("unknown message");
    }

    match from_utf8(&buffer[..length]) {
        Ok(request) => info!("rxd ---------------\n{}\n--------------------", request),
        Err(_e) => info!("could not convert message of length {} to utf8", length),
    }

    let html_raw = include_bytes!("../assets/webpage.html");

    let header1 = b"HTTP/1.1 200 OK\r\nContent-Length: ";
    let header2 = b"\r\n\r\n";

    let led_string = String::<3>::from(if shared_state.led.load(Ordering::Relaxed) {
        "on"
    } else {
        "off"
    });

    let button_string = String::<11>::from(if shared_state.button.load(Ordering::Relaxed) {
        "not pressed"
    } else {
        "pressed"
    });

    let content_length = html_raw.len() + led_string.as_bytes().len() + button_string.as_bytes().len() - 2; // -1 for escape chars

    socket.write(header1).await?;
    socket
        .write(String::<4>::from(content_length as u32).as_bytes())
        .await?; // 4 digits should be enough unless we increase buffer size
    socket.write(header2).await?;

    format_write!(socket, html_raw, b'%', led_string.as_bytes(), button_string.as_bytes());

    socket.flush().await?;

    Ok(())
}
