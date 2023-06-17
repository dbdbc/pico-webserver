#![allow(incomplete_features)]
#![allow(dead_code)]

fn format_httparse_error(err: &httparse::Error, fmt: defmt::Formatter) {
    use httparse::Error::*;
    match err {
        HeaderName => defmt::write!(fmt, "HeaderName, Invalid byte in header name."),
        HeaderValue => defmt::write!(fmt, "HeaderValue, Invalid byte in header value."),
        NewLine => defmt::write!(fmt, "NewLine, Invalid byte in new line."),
        Status => defmt::write!(fmt, "Status, Invalid byte in Response status."),
        Token => defmt::write!(fmt, "Token, Invalid byte where token is required."),
        TooManyHeaders => defmt::write!(
            fmt,
            "TooManyHeaders, Parsed more headers than provided buffer can contain."
        ),
        Version => defmt::write!(fmt, "Version, Invalid byte in HTTP version."),
    }
}

fn format_websocket_error(err: &embedded_websocket::Error, fmt: defmt::Formatter) {
    use embedded_websocket::Error::*;
    match err {
        InvalidOpCode => defmt::write!(fmt, "InvalidOpCode"),
        InvalidFrameLength => defmt::write!(fmt, "InvalidFrameLength"),
        InvalidCloseStatusCode => defmt::write!(fmt, "InvalidCloseStatusCode"),
        WebSocketNotOpen => defmt::write!(fmt, "WebSocketNotOpen"),
        WebsocketAlreadyOpen => defmt::write!(fmt, "WebsocketAlreadyOpen"),
        Utf8Error => defmt::write!(fmt, "Utf8Error"),
        Unknown => defmt::write!(fmt, "Unknown"),
        HttpHeader(err) => format_httparse_error(err, fmt),
        HttpHeaderNoPath => defmt::write!(fmt, "HttpHeaderNoPath"),
        HttpHeaderIncomplete => defmt::write!(fmt, "HttpHeaderIncomplete"),
        WriteToBufferTooSmall => defmt::write!(fmt, "WriteToBufferTooSmall"),
        ReadFrameIncomplete => defmt::write!(fmt, "ReadFrameIncomplete"),
        HttpResponseCodeInvalid(code) => defmt::write!(fmt, "HttpResponseCodeInvalid {:?}", code),
        AcceptStringInvalid => defmt::write!(fmt, "AcceptStringInvalid"),
        ConvertInfallible => defmt::write!(fmt, "ConvertInfallible"),
        RandCore => defmt::write!(fmt, "RandCore"),
        UnexpectedContinuationFrame => defmt::write!(fmt, "UnexpectedContinuationFrame"),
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
pub enum FramerError {
    TcpError(embassy_net::tcp::Error),
    FrameTooLarge(usize),
    Utf8(core::str::Utf8Error),
    HttpHeader(httparse::Error),
    WebSocket(embedded_websocket::Error),
}

impl defmt::Format for FramerError {
    fn format(&self, fmt: defmt::Formatter) {
        use FramerError::*;
        match self {
            TcpError(e) => e.format(fmt),
            FrameTooLarge(n) => defmt::write!(fmt, "FrameTooLarge: {}", n),
            Utf8(err) => format_utf8_error(err, fmt),
            HttpHeader(err) => format_httparse_error(err, fmt),
            WebSocket(err) => format_websocket_error(err, fmt),
        }
    }
}

#[derive(PartialEq, Eq, Debug)]
pub enum WebServerError {
    TcpError(embassy_net::tcp::Error),
    WebSocketError(embedded_websocket::Error),
    FramerError(FramerError),
}

impl defmt::Format for WebServerError {
    fn format(&self, fmt: defmt::Formatter) {
        match self {
            WebServerError::TcpError(err) => err.format(fmt),
            WebServerError::FramerError(err) => err.format(fmt),
            WebServerError::WebSocketError(err) => format_websocket_error(err, fmt),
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
        WebServerError::WebSocketError(err)
    }
}

impl From<FramerError> for WebServerError {
    fn from(err: FramerError) -> WebServerError {
        WebServerError::FramerError(err)
    }
}
impl From<httparse::Error> for WebServerError {
    fn from(err: httparse::Error) -> WebServerError {
        WebServerError::FramerError(FramerError::HttpHeader(err))
    }
}
impl From<embassy_net::tcp::Error> for FramerError {
    fn from(err: embassy_net::tcp::Error) -> FramerError {
        FramerError::TcpError(err)
    }
}
