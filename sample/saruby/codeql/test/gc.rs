use super::*;
fn alloc_by(c: &mut Ctx, klass: Value) -> Value { collect(c); klass }
pub fn alloc(c: &mut Ctx, klass: Value) -> Value { alloc_by(c, klass) }
pub fn collect(c: &mut Ctx) { c.sp += 0; }
