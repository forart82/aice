pub(crate) use aice_lang_registry::{
    AstSlicer, FirewallDiagnostic, LanguageAdapter,
};

pub type SyntaxIssue = FirewallDiagnostic;

pub trait AdapterBundle: LanguageAdapter + AstSlicer {}
impl<T: LanguageAdapter + AstSlicer> AdapterBundle for T {}
