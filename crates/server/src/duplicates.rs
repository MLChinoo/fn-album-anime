//! 查重：算指纹 → 与已有照片比较 → 分组给用户选择 → 确认后移到飞牛的回收站。
//!
//! 配对结果保存在 `dup_pairs`，分组在读取时现算，所以改扫描范围和最低相似度后不需要重新比对。
//! 删除记录只来自用户的确认；加入相册沿用写入队列，全部成功后才删除。

mod decide;
mod find;
mod groups;
mod remove;

pub use decide::{Choice, dismiss, resolve, undo};
pub use find::Finder;
#[cfg(test)]
pub use groups::groups;
pub use groups::{list, overview, progress, summary};
pub use remove::remove_step;

/// 一张照片失败这么多次就放弃
const MAX_ATTEMPTS: u32 = 3;
