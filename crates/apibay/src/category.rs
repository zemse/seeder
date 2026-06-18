//! apibay numeric category codes → human-readable labels.
//!
//! Mirrors the `print_category` table in the website's `main.js`. The first
//! digit is the top-level section (1 Audio, 2 Video, 3 Applications, 4 Games,
//! 5 Porn, 6 Other); `N00` is the section root.

/// Human-readable label for a category code (e.g. `303` → `"Applications >
/// UNIX"`, `200` → `"Video"`), or `None` for `0` / unknown codes.
pub fn category_label(code: u64) -> Option<&'static str> {
    Some(match code {
        100 => "Audio",
        101 => "Audio > Music",
        102 => "Audio > Audio Books",
        103 => "Audio > Sound clips",
        104 => "Audio > FLAC",
        199 => "Audio > Other",

        200 => "Video",
        201 => "Video > Movies",
        202 => "Video > Movies DVDR",
        203 => "Video > Music videos",
        204 => "Video > Movie Clips",
        205 => "Video > TV-Shows",
        206 => "Video > Handheld",
        207 => "Video > HD Movies",
        208 => "Video > HD TV-Shows",
        209 => "Video > 3D",
        210 => "Video > CAM/TS",
        211 => "Video > UHD/4k Movies",
        212 => "Video > UHD/4k TV-Shows",
        299 => "Video > Other",

        300 => "Applications",
        301 => "Applications > Windows",
        302 => "Applications > Mac/Apple",
        303 => "Applications > UNIX",
        304 => "Applications > Handheld",
        305 => "Applications > IOS(iPad/iPhone)",
        306 => "Applications > Android",
        399 => "Applications > Other OS",

        400 => "Games",
        401 => "Games > PC",
        402 => "Games > Mac/Apple",
        403 => "Games > PSx",
        404 => "Games > XBOX360",
        405 => "Games > Wii",
        406 => "Games > Handheld",
        407 => "Games > IOS(iPad/iPhone)",
        408 => "Games > Android",
        499 => "Games > Other OS",

        500 => "Porn",
        501 => "Porn > Movies",
        502 => "Porn > Movies DVDR",
        503 => "Porn > Pictures",
        504 => "Porn > Games",
        505 => "Porn > HD Movies",
        506 => "Porn > Movie Clips",
        507 => "Porn > UHD/4k Movies",
        599 => "Porn > Other",

        600 => "Other",
        601 => "Other > E-books",
        602 => "Other > Comics",
        603 => "Other > Pictures",
        604 => "Other > Covers",
        605 => "Other > Physibles",
        699 => "Other > Other",

        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::category_label;

    #[test]
    fn known_and_unknown_codes() {
        assert_eq!(category_label(303), Some("Applications > UNIX"));
        assert_eq!(category_label(200), Some("Video"));
        assert_eq!(category_label(601), Some("Other > E-books"));
        assert_eq!(category_label(0), None);
        assert_eq!(category_label(12345), None);
    }
}
