//! How files and classes are identified.

/// A file of the project: a source file, a declaration file or a template.
///
/// The id of a path never changes, and is not given to another one, for as long as the
/// [`Project`](crate::project::Project) lives. Ids are given in the order in which the files are
/// first asked for, which depends on the threads: never sort output by them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u32);

/// A class, as its place in the [`classes`](crate::record::FileRecord::classes) of its file.
///
/// Upstream identifies a class by its node. Like a node, this is only valid for one version of the
/// file: an update of the project can give the place to another class. Records therefore name
/// classes ([`SymbolRef`](crate::record::SymbolRef)), and only what is computed from the records,
/// which an update throws away, has ids of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClassId {
    /// The file that declares the class.
    pub file: FileId,
    /// The place among its classes.
    pub index: u32,
}
