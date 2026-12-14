//! The list of tool indices the Worker registers (worker/src/mcp.rs), read
//! from its source so a host test can compare it with the core's tool list.
//! The Worker crate builds for wasm32 only, so it has no tests of its own.

/// The indices in the `register!` call of the Worker, in order.
pub fn registered_indices(source: &str) -> Vec<usize> {
    const CALL: &str = "register!(b, listed, ctx,";
    let Some(at) = source.find(CALL) else {
        return Vec::new();
    };
    let rest = &source[at + CALL.len()..];
    let list = rest.split(");").next().unwrap_or("");
    let mut out: Vec<usize> = list
        .split(',')
        .filter_map(|n| n.trim().parse().ok())
        .collect();
    if cfg!(feature = "break_worker_tool_list") {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::registered_indices;
    use kb_core::tools::TOOLS;

    #[test]
    fn the_worker_registers_every_tool_of_the_core() {
        let src = include_str!("../worker/src/mcp.rs");
        let want: Vec<usize> = (0..TOOLS.len()).collect();
        assert_eq!(
            registered_indices(src),
            want,
            "the register! list in worker/src/mcp.rs must name every index of TOOLS"
        );
    }

    #[test]
    fn a_list_with_a_gap_is_seen() {
        let src = "register!(b, listed, ctx, 0, 1, 3);";
        assert_eq!(registered_indices(src), vec![0, 1, 3]);
    }

    #[test]
    fn a_source_without_the_call_gives_no_indices() {
        assert!(registered_indices("fn main() {}").is_empty());
    }
}
