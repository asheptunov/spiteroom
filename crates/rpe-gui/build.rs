mod app_icon;
#[path = "../brand_build.rs"]
mod brand_build;
#[path = "../build_info.rs"]
mod build_info;
fn main() {
    let brand = brand_build::emit();
    build_info::emit();
    app_icon::link(&brand);
}
