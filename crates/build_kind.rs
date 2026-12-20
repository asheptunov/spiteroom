/// Distribution marker only. It is not a signature or a trust decision.
pub fn classify(
    tag: Option<&str>,
    version: &str,
    release_profile: bool,
    actions_push: bool,
    head: Option<&str>,
    expected: Option<&str>,
) -> Result<&'static str, &'static str> {
    let Some(tag) = tag else {
        return Ok("development");
    };
    if !release_profile || !actions_push || tag.strip_prefix('v') != Some(version) {
        return Err("Official builds require the matching release tag in the release workflow");
    }
    if head.is_none() || head != expected {
        return Err("Release checkout does not match the Actions commit");
    }
    Ok("official")
}
