//! Headless check modes. Each one drives the real shell, then exits.

pub(crate) mod eventcheck;
pub(crate) mod realcheck;
pub(crate) mod record;
pub(crate) mod smoke;

fn coverage_seconds(spans: &[qn_engine::SpanMeta], state: &str) -> f64 {
    spans
        .iter()
        .filter(|span| span.state == state)
        .map(|span| span.t1 - span.t0)
        .sum()
}
