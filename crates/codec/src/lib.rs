//! One home for the small primitives several OpenStation crates need
//! (decision D11): hashes, checksums, hex and Base64.
//!
//! - [`hash`]: SHA-256, HMAC-SHA-256, SHA-1 and MD5, one-shot;
//! - [`checksum`]: CRC-32 (gzip, zip, PNG, binary event streams) and
//!   Adler-32 (zlib, the PNG writer);
//! - [`hex`]: bytes as lowercase hexadecimal text;
//! - [`base64`]: the standard alphabet (padded) and the URL-safe one
//!   (without padding).
//!
//! # Rules
//!
//! - **No dependencies, no `unsafe`.** Standard library only, so any crate
//!   of the workspace may use this one without pulling anything along.
//! - **Pinned by published vectors.** Every function is checked against the
//!   test vectors of the standard that defines it (RFC 1321, RFC 3174,
//!   FIPS 180-4, RFC 4231, RFC 4648, the CRC-32 check value).
//! - **MD5 and SHA-1 are for protocols that name them** (the digest sign-in
//!   of Robot Web Services 6, the WebSocket handshake, file names other
//!   programs build with them). Never use them in a new design or to protect
//!   anything.
//! - **Nothing here is constant-time.** New code that compares a secret (a
//!   MAC, a token) with text someone else sent does not use `==` on these
//!   functions' outputs without a note saying why that is safe there.
//!
//! What this crate refuses to hold: anything with a key pair (RSA stays with
//! its one caller in `ai-core`), random numbers, and anything that needs a
//! third-party crate.

#![forbid(unsafe_code)]

pub mod base64;
pub mod checksum;
pub mod hash;
pub mod hex;
