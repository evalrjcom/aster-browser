//! Browser engine paths shared by the GUI, integration tests, and fuzz targets.
pub mod address;
pub mod cancel;
pub mod cookies;
pub mod css;
pub mod document;
pub mod forms;
#[cfg(test)]
mod integration_tests;
pub mod network;
pub mod render;
