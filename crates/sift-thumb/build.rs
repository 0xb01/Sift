fn main() {
    let mut res = winresource::WindowsResource::new();
    res.set("ProductName", "Sift")
        .set("FileDescription", "Sift Video Thumbnail Provider")
        .set("CompanyName", "BNKZ")
        .set("LegalCopyright", "Copyright (c) BNKZ");
    let _ = res.compile();
}
