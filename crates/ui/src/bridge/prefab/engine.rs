//! 引擎分派层。新增引擎只需加一个 writer 并在 [`EngineTarget::parse`] 注册。

use std::path::Path;

use super::collect::ExportModel;
use super::{cocos2, ExportError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineTarget {
    CocosCreator24x,
}

impl EngineTarget {
    pub fn parse(engine: &str, version: &str) -> Result<Self, ExportError> {
        match (engine, version) {
            ("cocos-creator", "2.4.x") => Ok(Self::CocosCreator24x),
            ("cocos-creator", _) => Err(ExportError::Message(format!(
                "暂不支持 Cocos Creator 版本「{version}」，当前仅支持 2.4.x"
            ))),
            _ => Err(ExportError::Message(format!(
                "暂不支持引擎「{engine}」，当前仅支持 Cocos Creator 2.4.x"
            ))),
        }
    }

    pub fn write_assets(&self, model: &ExportModel, out: &Path) -> Result<(), ExportError> {
        match self {
            Self::CocosCreator24x => cocos2::write_assets(model, out),
        }
    }
}
