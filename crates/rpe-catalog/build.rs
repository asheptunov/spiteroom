#[path = "../brand_build.rs"]
mod brand_build;
#[path = "../build_info.rs"]
mod build_info;
fn main() {
    brand_build::emit();
    build_info::emit();
}
