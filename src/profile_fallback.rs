pub fn best<'a>(profiles: impl IntoIterator<Item = (&'a str, bool, bool)>) -> Option<String> {
    profiles
        .into_iter()
        .filter(|(_, _, enabled)| *enabled)
        .min_by_key(|(name, claude, _)| {
            (
                if name.to_lowercase().contains("review") {
                    0
                } else if *claude {
                    1
                } else {
                    2
                },
                *name,
            )
        })
        .map(|(name, _, _)| name.to_owned())
}
