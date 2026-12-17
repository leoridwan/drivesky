pub mod brain_lab;
pub mod command_bar;
pub mod dashboard;
pub mod history;
pub mod onboarding;
pub mod settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Command,
    History,
    Dashboard,
    BrainLab,
    Settings,
}
