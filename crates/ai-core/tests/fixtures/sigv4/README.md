# AWS Signature Version 4 test cases

Copied without change from the `aws-c-auth` repository of AWS Labs, for the
test `crates/ai-core/tests/sigv4_vectors.rs`.

- Source: https://github.com/awslabs/aws-c-auth/tree/main/tests/aws-signing-test-suite/v4
- Commit read: `24bae874ee6964b56f1ccc9aac6cae220f699907` (the head of `main` on
  2026-12-23, committed 2026-12-16); each file was downloaded from
  `https://raw.githubusercontent.com/awslabs/aws-c-auth/24bae874ee6964b56f1ccc9aac6cae220f699907/tests/aws-signing-test-suite/v4/<case>/<file>`.
- Licence: Apache License 2.0 (the repository's `LICENSE`,
  https://www.apache.org/licenses/LICENSE-2.0), free for commercial use. The
  repository's `NOTICE` file reads:

  ```
  AWS C Auth
  Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
  SPDX-License-Identifier: Apache-2.0.
  ```

## What was copied

16 of the suite's case folders, each with six of its files (the header-signing
files; the query-signing files are not used):

| File | What it is |
|---|---|
| `context.json` | the credentials, region, service, time and the switches `normalize` and `sign_body` |
| `request.txt` | the request to sign |
| `header-canonical-request.txt` | the canonical request |
| `header-string-to-sign.txt` | the string to sign |
| `header-signature.txt` | the signature |
| `header-signed-request.txt` | the request with its signature headers |

Cases: `get-vanilla`, `get-vanilla-query`, `get-vanilla-query-order-encoded`,
`get-vanilla-empty-query-key`, `get-vanilla-query-unreserved`, `get-unreserved`,
`get-utf8`, `get-space-normalized`, `get-slashes-normalized`,
`get-slashes-unnormalized`, `get-header-value-trim`, `get-header-key-duplicate`,
`get-vanilla-with-session-token`, `post-vanilla`, `post-sts-header-before`,
`post-x-www-form-urlencoded`.

Left out on purpose: `get-header-value-multiline` (folded header lines, which
OpenStation never sends) and `post-sts-header-after` (it leaves the session token
out of the signature; OpenStation signs it, as botocore and AWS's cURL examples
send it).

The credentials in the files (`AKIDEXAMPLE`, `wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY`)
are AWS's published example values, not real keys.

The files keep the repository's bytes: LF line endings and no newline at the end of
the expected-output files (`.gitattributes` stores text with LF).
