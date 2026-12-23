// Release builds are a windowed program; without this Windows opens a terminal next to the app. It only works in this file.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() { music_windows::run(); }
