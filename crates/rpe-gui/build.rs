mod app_icon;
#[path = "../build_info.rs"]
mod build_info;
fn main() {
    build_info::emit();
    app_icon::link();
}
