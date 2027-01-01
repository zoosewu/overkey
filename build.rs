fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/overkey.ico");
    for (binary, name) in [("overkey", "Overkey"), ("overkey-editor", "Overkey 設定")] {
        let mut resource = winresource::WindowsResource::new();
        // 工作管理員顯示的是 FileDescription。
        resource.set_icon("assets/overkey.ico").set("FileDescription", name);
        resource.compile_for(binary)?;
    }
    Ok(())
}
