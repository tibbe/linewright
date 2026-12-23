use crate::store::local::Write;

pub fn clone_of(branch: &str) -> Write {
    Write::Clone {
        branch: branch.into(),
    }
}
