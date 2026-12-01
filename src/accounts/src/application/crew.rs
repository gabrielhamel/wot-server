use crate::{AccountSnapshot, GarageCatalog, ProgressionError};

#[tracing::instrument(name = "accounts.crew_skins.check_purchase_limit", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.item = item, input.count = count), err)]
pub(crate) fn check_crew_skin_limit(
    catalog: &GarageCatalog,
    snapshot: &AccountSnapshot,
    item: i32,
    count: u32,
) -> Result<(), ProgressionError> {
    if let Some(ownership) = catalog.crew_skin_purchase_limit(snapshot, item)? {
        ownership.check(count)?;
    }
    Ok(())
}
