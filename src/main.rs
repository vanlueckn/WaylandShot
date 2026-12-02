mod config;
mod editor;
mod tools;
mod upload;

fn main() {
    env_logger::init();
    let cfg = config::Config::load();
    println!("{}", upload::builtin_services().len() + cfg.uploaders.custom_uploaders.len());
}
