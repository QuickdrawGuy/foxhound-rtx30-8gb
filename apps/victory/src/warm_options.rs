//! Shared parsing for pipeline warm-up and XSEmu's custom-runner command.
#![cfg_attr(not(windows), allow(dead_code))]

use std::path::PathBuf;

#[derive(clap::Args, Debug)]
pub(crate) struct WarmOptions {
    /// Optional game paths: translate shaders before warming pipelines.
    /// XSEmu custom runners invoke `warm --jobs N <game directory>`.
    #[arg(value_name = "GAME_PATH", conflicts_with = "these")]
    pub(crate) paths: Vec<PathBuf>,
    /// Processes at once (default: two thirds of the logical cores).
    #[arg(long)]
    pub(crate) jobs: Option<usize>,
    /// At most this many pipelines.
    #[arg(long)]
    pub(crate) limit: Option<usize>,
    /// Those made before too.
    #[arg(long)]
    pub(crate) again: bool,
    /// Only the pipelines earlier runs drew with.
    #[arg(long)]
    pub(crate) used: bool,
    /// What the processes the pipeline warmer starts are given.
    #[arg(long, hide = true)]
    pub(crate) these: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        options: WarmOptions,
    }

    #[test]
    fn xsemu_warm_accepts_the_game_path_and_worker_count() {
        let options = Cli::try_parse_from(["warm", "--jobs", "4", r"C:\Games\Owned title"])
            .unwrap()
            .options;
        assert_eq!(options.jobs, Some(4));
        assert_eq!(options.paths, vec![PathBuf::from(r"C:\Games\Owned title")]);
        assert!(!options.again && !options.used && options.limit.is_none());
        assert!(options.these.is_none());
    }

    #[test]
    fn xsemu_paths_are_positional_arguments_not_split_words() {
        let options = Cli::try_parse_from(["warm", "/owned title", "--jobs", "2"])
            .unwrap()
            .options;
        assert_eq!(options.paths, vec![PathBuf::from("/owned title")]);
        assert_eq!(options.jobs, Some(2));
    }

    #[test]
    fn bare_pipeline_warm_keeps_its_original_defaults() {
        let options = Cli::try_parse_from(["warm"]).unwrap().options;
        assert!(options.paths.is_empty());
        assert!(options.jobs.is_none() && options.limit.is_none() && options.these.is_none());
        assert!(!options.again && !options.used);
    }

    #[test]
    fn recorded_pipeline_and_retry_options_remain_available() {
        let options = Cli::try_parse_from(["warm", "--used", "--again", "--limit", "9"])
            .unwrap()
            .options;
        assert!(options.used && options.again);
        assert_eq!(options.limit, Some(9));
        assert!(options.paths.is_empty());
    }

    #[test]
    fn internal_pipeline_worker_does_not_translate_shaders_again() {
        let options = Cli::try_parse_from(["warm", "--these", "1,2,3"])
            .unwrap()
            .options;
        assert_eq!(options.these.as_deref(), Some("1,2,3"));
        assert!(options.paths.is_empty());
    }

    #[test]
    fn internal_pipeline_worker_rejects_an_unexpected_game_path() {
        let error = Cli::try_parse_from(["warm", "--these", "1", "/owned title"])
            .err()
            .expect("worker and game-path modes must be separate");
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }
}
