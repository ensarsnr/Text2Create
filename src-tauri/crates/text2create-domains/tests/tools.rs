//! The built-in tools (ADR-0032) and the domains agree: every tool performs
//! an action kind that a domain of this build declares, and its artifact
//! outputs are artifact kinds of a domain.

use text2create_domains::registry;
use text2create_tools::OutputKind;

#[test]
fn every_built_in_tool_performs_a_declared_action() {
    let domains = registry();
    let tools = text2create_tools::builtin::registry();
    let mut count = 0;
    for tool in tools.descriptors() {
        count += 1;
        let codec = domains
            .get(tool.id.domain())
            .unwrap_or_else(|| panic!("no domain for {}", tool.id.as_str()));
        assert!(
            codec.action_kinds().contains(&tool.id.name()),
            "{} is not an action kind of its domain",
            tool.id.as_str()
        );
        for output in &tool.outputs {
            if let OutputKind::Artifact { kind } = &output.kind {
                let codec = domains.get(kind.domain()).unwrap();
                assert!(
                    codec.artifact_kinds().contains(&kind.name()),
                    "{} is not an artifact kind",
                    kind.as_str()
                );
            }
        }
    }
    assert!(count > 0);
}
