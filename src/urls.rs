fn encoded(pairs: &[(&str, &str)]) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

pub fn list_url(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else {
        format!("/?{}", encoded(&[("path", path)]))
    }
}

pub fn flash_url(path: &str, key: &str, message: &str) -> String {
    if path.is_empty() {
        format!("/?{}", encoded(&[(key, message)]))
    } else {
        format!("/?{}", encoded(&[("path", path), (key, message)]))
    }
}

pub fn download_url(path: &str) -> String {
    format!("/download?{}", encoded(&[("path", path)]))
}
