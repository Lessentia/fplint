//! Чистая часть анализатора: текст на входе, значения на выходе.
//! Файлы читает и процессы запускает только `main.rs`.

pub mod args;
pub mod boundaries;
pub mod diff;
pub mod json;
pub mod lexer;
pub mod lints;
pub mod report;
pub mod rules;

pub mod config;
pub mod context;
pub mod graph;
pub mod metadata;
pub mod mutate;
pub mod repair;
pub mod review;
pub mod seal;
pub mod sigindex;
pub mod telemetry;
