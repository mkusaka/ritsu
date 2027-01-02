use ritsu_http_proto::{
    h2::streams::{Error, Request},
    Headers, Limits, ParseError,
};

pub(crate) struct HeaderPolicy {
    pub limits: Limits,
    /// Told the configured limit, or the code of a budget that is not one of them.
    pub rejected: Box<dyn Fn(u32, Result<ParseError, Error>) + Send + Sync>,
}

impl HeaderPolicy {
    pub fn head(&self, head: &Request) -> Result<(), ParseError> {
        let line = head.method.as_str().len() + head.target().len();
        if line > self.limits.start_line {
            return Err(ParseError::StartLineTooLong);
        }
        let bytes = line + head.scheme().len() + head.authority().len();
        self.fields(head.headers(), bytes, false)
    }

    pub fn fields(
        &self,
        fields: &Headers,
        mut bytes: usize,
        trailers: bool,
    ) -> Result<(), ParseError> {
        if fields.len() > self.limits.headers {
            return Err(ParseError::TooManyHeaders);
        }
        for (name, value) in fields.iter() {
            let len = name.len() + value.len();
            if len > self.limits.header_line {
                return Err(ParseError::HeaderTooLong);
            }
            bytes += len;
        }
        if trailers && bytes > self.limits.trailer_bytes {
            return Err(ParseError::TrailersTooLarge);
        }
        if !trailers && bytes > self.limits.head_bytes {
            return Err(ParseError::HeadTooLarge);
        }
        Ok(())
    }
}
