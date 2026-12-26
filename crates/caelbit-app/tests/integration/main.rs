mod common;

#[cfg(any(target_os = "linux", windows))]
mod app_flow;
mod claude_settings;
mod examples;
mod extension_choices;
mod extension_picker;
mod extensions_on_open;
mod multipliers;
mod not_there;
mod odd_input;
mod one_file_tables;
mod readmes;
mod right_place;
mod settings_file;
mod table_columns;
mod table_version;
mod value_names;
mod window;
mod within_bounds;
