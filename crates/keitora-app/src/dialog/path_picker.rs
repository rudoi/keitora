//! The platform's path prompt behind [`PathPicker`], a global that tests and demos replace:
//! the add-project dialog's folder chooser and the herdr program chooser
//! (`browseForHerdr`'s `open({ directory: false })`).

use std::path::PathBuf;
use std::rc::Rc;

use futures::channel::oneshot;
use gpui_kit::{App, Global, PathPromptOptions};

/// A path the user picked, or `None` when they cancelled.
pub type Picked = oneshot::Receiver<Option<PathBuf>>;

/// Answers every path prompt in place of the platform's (tests and demos).
#[derive(Clone)]
pub struct PathPicker(pub Rc<dyn Fn(&mut App) -> Picked>);

impl Global for PathPicker {}

impl PathPicker {
    /// Answer every path prompt with `f` from now on (tests and demos).
    #[cfg(any(test, feature = "screenshot"))]
    pub fn set(cx: &mut App, f: impl Fn() -> Option<PathBuf> + 'static) {
        cx.set_global(PathPicker(Rc::new(move |_| {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(f());
            rx
        })));
    }

    /// Ask for one folder now, under `title`.
    pub fn folder(title: &'static str, cx: &mut App) -> Picked {
        pick(false, title, cx)
    }

    /// Ask for one file now, under `title`.
    pub fn file(title: &'static str, cx: &mut App) -> Picked {
        pick(true, title, cx)
    }
}

/// The global's answer when one is set, else the platform's prompt: one file (`files`) or
/// one folder.
fn pick(files: bool, title: &'static str, cx: &mut App) -> Picked {
    if let Some(picker) = cx.try_global::<PathPicker>().cloned() {
        return (picker.0)(cx);
    }
    let answer = cx.prompt_for_paths(PathPromptOptions {
        files,
        directories: !files,
        multiple: false,
        prompt: Some(title.into()),
    });
    let (tx, rx) = oneshot::channel();
    cx.background_executor()
        .spawn(async move {
            let path = answer
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|mut v| (!v.is_empty()).then(|| v.remove(0)));
            let _ = tx.send(path);
        })
        .detach();
    rx
}
