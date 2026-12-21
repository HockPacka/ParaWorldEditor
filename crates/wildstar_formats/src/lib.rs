//! Reusable native Rust readers for original WildStar file formats.
//! No Bevy dependency; no intermediary JSON, CSV or DLL.
pub mod archive;
pub mod area;
pub(crate) mod binary;
pub mod assets;
pub mod dgn;
pub mod i3;
pub mod m3;
pub mod sky;
pub mod sky_cloud;
pub mod tbl;
pub mod table_write;
pub mod tangents;
pub mod tex;
pub mod zone;
