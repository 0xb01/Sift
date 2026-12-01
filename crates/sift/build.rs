fn main() {
    println!("cargo:rerun-if-changed=../../assets/sift.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("../../assets/sift.ico", "1")
        .set("ProductName", "Sift")
        .set("FileDescription", "Sift")
        .set("CompanyName", "BNKZ")
        .set("LegalCopyright", "Copyright (c) BNKZ");
    res.compile().expect("failed to compile Windows resources");
}
