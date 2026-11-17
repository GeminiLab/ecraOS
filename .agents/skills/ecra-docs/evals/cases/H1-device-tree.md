# H1-device-tree

补全或修订 DeviceTreeNodeExt 的文档，使调用者能理解各查询的结果及使用条件。仅返回完整 trait 文档与定义，不改实现。

## Source

DeviceTreeNodeExt from exarch/src/parts/platform/dt.rs. Documentation removed. Modules and concrete implementation omitted.

Both supported node representations implement property() by iterating properties, comparing exact names, propagating iterator/name errors, returning the first match or Ok(None). node_name() borrows the DTB name. PropReader decodes big-endian integers and errors on invalid offsets or malformed strings. iter_str() is fallible. Implementations borrow the existing DTB and neither allocate nor mutate it. u64 indices count 64-bit elements, not DTB 32-bit cells.

```rust

use fdt_rs::{
    base::{DevTreeNode, DevTreeProp},
    error::DevTreeError,
    prelude::{FallibleIterator, PropReader},
    spec::Phandle,
};

pub mod index;
pub mod reserved;

#[cfg(test)]
mod tests;

pub trait DeviceTreeNodeExt<'dt> {
    type Property: PropReader<'dt>;

    fn property(&self, name: &str) -> Result<Option<Self::Property>, DevTreeError>;

    fn has_property(&self, name: &str) -> Result<bool, DevTreeError> {
        Ok(self.property(name)?.is_some())
    }

    fn string_property(&self, name: &str) -> Result<Option<&'dt str>, DevTreeError> {
        self.property(name)?
            .map(|property| property.str())
            .transpose()
    }

    fn u32_property(&self, name: &str, index: usize) -> Result<Option<u32>, DevTreeError> {
        self.property(name)?
            .map(|property| {
                // fdt-rs 0.4.5 computes index * 4 and offset + 4 using plain arithmetic.
                // Either can overflow, causing a panic or a wrapped offset to pass its bounds check.
                // Comparing element counts first avoids both overflowing calculations.
                if index >= property.length() / core::mem::size_of::<u32>() {
                    return Err(DevTreeError::InvalidOffset);
                }
                property.u32(index)
            })
            .transpose()
    }

    fn u64_property(&self, name: &str, index: usize) -> Result<Option<u64>, DevTreeError> {
        self.property(name)?
            .map(|property| {
                // see `u32_property` for the reason checking element counts first
                if index >= property.length() / core::mem::size_of::<u64>() {
                    return Err(DevTreeError::InvalidOffset);
                }
                property.u64(index)
            })
            .transpose()
    }

    fn phandle_property(&self, name: &str) -> Result<Option<Phandle>, DevTreeError> {
        self.property(name)?
            .map(|property| property.phandle(0))
            .transpose()
    }

    fn is_device_type(&self, value: &str) -> Result<bool, DevTreeError> {
        Ok(self.string_property("device_type")? == Some(value))
    }

    fn is_compatible(&self, value: &str) -> Result<bool, DevTreeError> {
        let Some(property) = self.property("compatible")? else {
            return Ok(false);
        };
        let mut values = property.iter_str();
        while let Some(candidate) = values.next()? {
            if candidate == value {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn is_enabled(&self) -> Result<bool, DevTreeError> {
        Ok(matches!(
            self.string_property("status")?,
            None | Some("okay" | "ok")
        ))
    }

    fn node_name(&self) -> Result<&'dt str, DevTreeError>;

    fn node_kind(&self) -> Result<&'dt str, DevTreeError> {
        Ok(self.node_name()?.split('@').next().unwrap_or_default())
    }

    fn is_node_kind(&self, kind: &str) -> Result<bool, DevTreeError> {
        Ok(self.node_kind()? == kind)
    }
}
```
