#[path = "../brand_build.rs"]
mod brand_build;

fn main() {
    brand_build::emit();
}
