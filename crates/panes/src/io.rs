//! Reading and writing messages, with limits on their size.
use crate::messages::{parse, FromProgram, ToProgram};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

/// The longest line.
pub const MAX_LINE: usize = 1024 * 1024;
/// The most bytes after a line: a raw picture of 4096 x 4096.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("a line is longer than 1 MB")]
    LongLine,
    #[error("{0} bytes are more than a message may have")]
    TooManyBytes(usize),
    /// Where the next message starts is not known after this.
    #[error("a line is not a message ({why}): {line}")]
    NotAMessage { why: String, line: String },
}

/// The next message and its bytes, or `None` at the end.
pub async fn read<R: AsyncBufRead + Unpin>(
    from: &mut R,
) -> Result<Option<(FromProgram, Vec<u8>)>, ReadError> {
    let mut line = Vec::new();
    let mut limited = (&mut *from).take(MAX_LINE as u64 + 1);
    if limited.read_until(b'\n', &mut line).await? == 0 {
        return Ok(None);
    }
    if line.len() > MAX_LINE {
        return Err(ReadError::LongLine);
    }
    let line = String::from_utf8_lossy(&line);
    let (message, count) = parse(line.trim_end()).map_err(|e| ReadError::NotAMessage {
        why: e.to_string(),
        line: line.chars().take(200).collect(),
    })?;
    if count > MAX_BYTES {
        return Err(ReadError::TooManyBytes(count));
    }
    let mut bytes = vec![0; count];
    from.read_exact(&mut bytes).await?;
    Ok(Some((message, bytes)))
}

/// A message as a line.
pub fn line(message: &ToProgram) -> Vec<u8> {
    let mut out = serde_json::to_vec(message).unwrap_or_default();
    out.push(b'\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bytes_may_hold_line_ends() {
        let mut data: &[u8] =
            b"{\"type\":\"image\",\"id\":\"a\",\"format\":\"png\",\"bytes\":4}\n\n{\n}{\"type\":\"log\",\"text\":\"b\"}\n";
        let (_, bytes) = read(&mut data).await.unwrap().unwrap();
        assert_eq!(bytes, b"\n{\n}");
        let (next, bytes) = read(&mut data).await.unwrap().unwrap();
        assert_eq!(next, FromProgram::Log { text: "b".into() });
        assert!(bytes.is_empty());
        assert!(read(&mut data).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_line_without_end_is_not_kept_reading() {
        let data = vec![b'x'; MAX_LINE + 10];
        assert!(matches!(
            read(&mut data.as_slice()).await,
            Err(ReadError::LongLine)
        ));
    }

    #[tokio::test]
    async fn a_size_that_is_too_large_reserves_nothing() {
        let mut data: &[u8] =
            b"{\"type\":\"image\",\"id\":\"a\",\"format\":\"png\",\"bytes\":99999999999}\n";
        assert!(matches!(
            read(&mut data).await,
            Err(ReadError::TooManyBytes(_))
        ));
    }
}
