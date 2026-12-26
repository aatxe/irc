//! Implementation of line-delimiting codec for Tokio.

#[cfg(feature = "encoding")]
use std::io;

use bytes::BytesMut;
#[cfg(feature = "encoding")]
use encoding_rs::{EncoderResult, Encoding};
use tokio_util::codec::{Decoder, Encoder};

use crate::error;

/// A line-based codec parameterized by an encoding.
pub struct LineCodec {
    #[cfg(feature = "encoding")]
    encoding: &'static Encoding,
    next_index: usize,
}

impl LineCodec {
    /// Creates a new instance of LineCodec from the specified encoding.
    pub fn new(label: &str) -> error::Result<LineCodec> {
        Ok(LineCodec {
            #[cfg(feature = "encoding")]
            encoding: match Encoding::for_label_no_replacement(label.as_bytes()) {
                Some(x) => x,
                None => {
                    return Err(error::ProtocolError::Io(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        &format!("Attempted to use unknown codec {}.", label)[..],
                    )));
                }
            },
            next_index: 0,
        })
    }
}

impl Decoder for LineCodec {
    type Item = String;
    type Error = error::ProtocolError;

    fn decode(&mut self, src: &mut BytesMut) -> error::Result<Option<String>> {
        if let Some(offset) = src[self.next_index..].iter().position(|b| *b == b'\n') {
            // Remove the next frame from the buffer.
            let line = src.split_to(self.next_index + offset + 1);

            // Set the search start index back to 0 since we found a newline.
            self.next_index = 0;

            #[cfg(feature = "encoding")]
            {
                // Decode the line using the codec's encoding, replacing malformed sequences
                // with U+FFFD.
                let (data, _had_errors) = self.encoding.decode_without_bom_handling(&line);
                Ok(Some(data.into_owned()))
            }

            #[cfg(not(feature = "encoding"))]
            {
                // Decode the line as UTF-8, replacing malformed sequences with U+FFFD.
                Ok(Some(String::from_utf8_lossy(&line).into_owned()))
            }
        } else {
            // Set the search start index to the current length since we know that none of the
            // characters we've already looked at are newlines.
            self.next_index = src.len();
            Ok(None)
        }
    }
}

impl Encoder<String> for LineCodec {
    type Error = error::ProtocolError;

    fn encode(&mut self, msg: String, dst: &mut BytesMut) -> error::Result<()> {
        #[cfg(feature = "encoding")]
        {
            // Encode the message using the codec's encoding and write it to the output buffer.
            dst.extend(encode_with_replacement(self.encoding, &msg)?);
        }

        #[cfg(not(feature = "encoding"))]
        {
            dst.extend(msg.into_bytes());
        }

        Ok(())
    }
}

/// Encodes `src` with `encoding`, replacing characters that the encoding cannot represent
/// with `?`.
///
/// `Encoding::encode` would replace them with HTML numeric character references (`&#...;`)
/// instead, which makes no sense on IRC.
#[cfg(feature = "encoding")]
fn encode_with_replacement(encoding: &'static Encoding, mut src: &str) -> error::Result<Vec<u8>> {
    let mut encoder = encoding.new_encoder();
    let mut dst = Vec::new();
    loop {
        let needed = encoder
            .max_buffer_length_from_utf8_without_replacement(src.len())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Message too long to encode as {}.", encoding.name()),
                )
            })?;
        dst.reserve(needed);
        let (result, read) =
            encoder.encode_from_utf8_to_vec_without_replacement(src, &mut dst, true);
        src = &src[read..];
        match result {
            EncoderResult::InputEmpty => return Ok(dst),
            EncoderResult::OutputFull => {}
            // On `Unmappable` the encoder has returned to its ASCII state (this matters for
            // ISO-2022-JP), so a plain `?` byte is valid output.
            EncoderResult::Unmappable(_) => dst.push(b'?'),
        }
    }
}

#[cfg(test)]
mod test {
    use super::LineCodec;
    use bytes::BytesMut;
    use tokio_util::codec::Decoder;
    #[cfg(feature = "encoding")]
    use tokio_util::codec::Encoder;

    #[test]
    fn decode_malformed_utf8_as_replacement_character() {
        let mut codec = LineCodec::new("utf-8").unwrap();
        // The first line is encoded as ISO-8859-1, the second one as UTF-8.
        let mut src = BytesMut::from(&b"PRIVMSG #c :caf\xe9\r\nPRIVMSG #c :caf\xc3\xa9\r\n"[..]);
        assert_eq!(
            codec.decode(&mut src).unwrap().as_deref(),
            Some("PRIVMSG #c :caf\u{fffd}\r\n")
        );
        assert_eq!(
            codec.decode(&mut src).unwrap().as_deref(),
            Some("PRIVMSG #c :caf\u{e9}\r\n")
        );
        assert_eq!(codec.decode(&mut src).unwrap(), None);
    }

    #[cfg(feature = "encoding")]
    fn encode(label: &str, msg: &str) -> Vec<u8> {
        let mut dst = BytesMut::new();
        LineCodec::new(label)
            .unwrap()
            .encode(msg.to_owned(), &mut dst)
            .unwrap();
        dst.to_vec()
    }

    #[cfg(feature = "encoding")]
    #[test]
    fn unknown_label_is_rejected() {
        assert!(LineCodec::new("not-an-encoding").is_err());
        // Labels that map to the WHATWG "replacement" encoding would make every line decode
        // to a single U+FFFD, so they are rejected too.
        assert!(LineCodec::new("iso-2022-kr").is_err());
    }

    #[cfg(feature = "encoding")]
    #[test]
    fn encode_unmappable_as_question_mark() {
        assert_eq!(encode("latin1", "a\u{3042}b\r\n"), b"a?b\r\n");
        // ISO-2022-JP is stateful: the `?` must be written in the ASCII state.
        assert_eq!(
            encode("iso-2022-jp", "\u{3042}\u{e9}\r\n"),
            b"\x1b$B$\"\x1b(B?\r\n"
        );
    }
}
