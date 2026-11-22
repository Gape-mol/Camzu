fn main() -> Result<(), Box<dyn std::error::Error>> {
    slint_build::compile("ui/main.slint")?;

    // Incrusta el icono en el .exe (explorador, barra de tareas, Alt+Tab).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icons/camzu.ico");
        res.set("ProductName", "Camzu");
        res.set("FileDescription", "Camzu");
        res.compile()?;
    }
    println!("cargo:rerun-if-changed=assets/icons/camzu.ico");
    Ok(())
}
