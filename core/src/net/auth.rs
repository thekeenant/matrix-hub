//! Bearer token check for the endpoints that change the device.

/// Whether an `Authorization` header carries `secret`. An empty secret
/// matches nothing, so leaving one blank turns its endpoints off.
pub fn bearer_matches(header: Option<&str>, secret: &str) -> bool {
    let Some(token) = header.and_then(|h| h.strip_prefix("Bearer ")) else {
        return false;
    };
    // Compare in full regardless of where they differ
    !secret.is_empty()
        && token.len() == secret.len()
        && token
            .bytes()
            .zip(secret.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

#[cfg(test)]
mod tests {
    use super::bearer_matches;
    use googletest::prelude::*;

    #[gtest]
    fn accepts_only_the_exact_secret() {
        expect_that!(bearer_matches(Some("Bearer s3cret"), "s3cret"), eq(true));
        for wrong in ["Bearer s3creT", "Bearer s3cre", "s3cret", "Bearer "] {
            expect_that!(bearer_matches(Some(wrong), "s3cret"), eq(false));
        }
        expect_that!(bearer_matches(None, "s3cret"), eq(false));
        expect_that!(bearer_matches(Some("Bearer "), ""), eq(false));
    }
}
