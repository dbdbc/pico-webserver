#![allow(incomplete_features)]

fn format_httparse_error(err: &httparse::Error, fmt: defmt::Formatter) {
    use httparse::Error::*;
    match err {
        HeaderName => defmt::write!(fmt, "httparse: HeaderName, Invalid byte in header name."),
        HeaderValue => defmt::write!(fmt, "httparse: HeaderValue, Invalid byte in header value."),
        NewLine => defmt::write!(fmt, "httparse: NewLine, Invalid byte in new line."),
        Status => defmt::write!(fmt, "httparse: Status, Invalid byte in Response status."),
        Token => defmt::write!(fmt, "httparse: Token, Invalid byte where token is required."),
        TooManyHeaders => defmt::write!(
            fmt,
            "httparse: TooManyHeaders, Parsed more headers than provided buffer can contain."
        ),
        Version => defmt::write!(fmt, "httparse: Version, Invalid byte in HTTP version."),
    }
}

fn format_websocket_error(err: &embedded_websocket::Error, fmt: defmt::Formatter) {
    use embedded_websocket::Error::*;
    match err {
        InvalidOpCode => defmt::write!(fmt, "WebSocketError: InvalidOpCode"),
        InvalidFrameLength => defmt::write!(fmt, "WebSocketError: InvalidFrameLength"),
        InvalidCloseStatusCode => defmt::write!(fmt, "WebSocketError: InvalidCloseStatusCode"),
        WebSocketNotOpen => defmt::write!(fmt, "WebSocketError: WebSocketNotOpen"),
        WebsocketAlreadyOpen => defmt::write!(fmt, "WebSocketError: WebsocketAlreadyOpen"),
        Utf8Error => defmt::write!(fmt, "WebSocketError: Utf8Error"),
        Unknown => defmt::write!(fmt, "WebSocketError: Unknown"),
        HttpHeader(err) => format_httparse_error(err, fmt),
        HttpHeaderNoPath => defmt::write!(fmt, "WebSocketError: HttpHeaderNoPath"),
        HttpHeaderIncomplete => defmt::write!(fmt, "WebSocketError: HttpHeaderIncomplete"),
        WriteToBufferTooSmall => defmt::write!(fmt, "WebSocketError: WriteToBufferTooSmall"),
        ReadFrameIncomplete => defmt::write!(fmt, "WebSocketError: ReadFrameIncomplete"),
        HttpResponseCodeInvalid(code) => defmt::write!(fmt, "WebSocketError: HttpResponseCodeInvalid {:?}", code),
        AcceptStringInvalid => defmt::write!(fmt, "WebSocketError: AcceptStringInvalid"),
        ConvertInfallible => defmt::write!(fmt, "WebSocketError: ConvertInfallible"),
        RandCore => defmt::write!(fmt, "WebSocketError: RandCore"),
        UnexpectedContinuationFrame => defmt::write!(fmt, "WebSocketError: UnexpectedContinuationFrame"),
    }
}

fn format_utf8_error(err: &core::str::Utf8Error, fmt: defmt::Formatter) {
    defmt::write!(
        fmt,
        "Utf8Error: valid up to {}, error len {}",
        err.valid_up_to(),
        err.error_len()
    )
}

#[derive(PartialEq, Eq, Debug)]
pub enum WebServerError {
    TcpError(embassy_net::tcp::Error),
    WebSocket(embedded_websocket::Error),
    FrameTooLarge(usize),
    Utf8(core::str::Utf8Error),
    HttpHeader(httparse::Error),
}

impl defmt::Format for WebServerError {
    fn format(&self, fmt: defmt::Formatter) {
        use WebServerError::*;
        match self {
            TcpError(err) => defmt::write!(fmt, "{}", err), // calling err.format completely stops the program without printing
            FrameTooLarge(n) => defmt::write!(fmt, "FrameTooLarge: {}", n),
            Utf8(err) => format_utf8_error(err, fmt),
            HttpHeader(err) => format_httparse_error(err, fmt),
            WebSocket(err) => format_websocket_error(err, fmt),
        }
    }
}

impl From<embassy_net::tcp::Error> for WebServerError {
    fn from(err: embassy_net::tcp::Error) -> WebServerError {
        WebServerError::TcpError(err)
    }
}

impl From<embedded_websocket::Error> for WebServerError {
    fn from(err: embedded_websocket::Error) -> WebServerError {
        WebServerError::WebSocket(err)
    }
}

impl From<httparse::Error> for WebServerError {
    fn from(err: httparse::Error) -> WebServerError {
        WebServerError::HttpHeader(err)
    }
}
