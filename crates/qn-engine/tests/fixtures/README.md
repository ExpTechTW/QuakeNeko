# qn-engine fixtures

`frame_v1.bin` is a version-1 viewport frame produced by
`frame::tests::canonical` (`encode_frame` of a two-column row). The Rust
golden test compares `encode_frame` against these bytes. The TypeScript
decoder will use the same file.

Regenerate by writing `encode_frame` of `frame::tests::canonical` to this file
after an intentional layout change. The test compares with `include_bytes!`.
