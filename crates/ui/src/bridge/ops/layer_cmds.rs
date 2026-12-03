// 图层命令层（P1）：新建 / 复制 / 合并 / 拼合 / 栅格化 / 对齐 / 分布 +
// 多选与批量属性。几何与撤销都在 core（`Document::*`），这里只负责
// 「拿当前多选 → 调 core → 刷新面板与预览」。
use super::super::*;
use std::collections::{HashMap, HashSet};

/// 选择集的「面板视图」：整组选中的组、主组、需要单独高亮的图层行
/// （算法与语义见 `Bridge::selection_view`）。
struct SelectionView {
    groups: Vec<u32>,
    primary_group: i32,
    panel_layers: Vec<u32>,
}

/// 面板多选的模式（QML 传进来）：0 = 单选替换（默认分支），1 = Ctrl
/// 切换，2 = Shift 连选。
pub(in crate::bridge) const SEL_TOGGLE: i32 = 1;
pub(in crate::bridge) const SEL_RANGE: i32 = 2;
/// 画布 Ctrl+点专用：**并进**多选并设为主选中层，绝不从集合里摘掉。
///
/// 为什么不用 `SEL_TOGGLE`：画布上的 Ctrl 还兼「拖动时临时关吸附」
/// （A18-1），起手那一刻分不清用户是要多选还是要多选 + 拖。若在按下时就
/// 切换，点中的层可能被摘掉、拖动便落到别的层上。于是按下只做加法，
/// 「摘掉」留到松手且没有位移时再补（见 `CanvasSurface.onReleased`）。
pub(in crate::bridge) const SEL_ADD_PRIMARY: i32 = 3;

impl qobject::Bridge {
    /// 当前多选在图层的**下标**（升序、去重、已剔除失效条目）。
    ///
    /// 空集合时退化成「主选中层」，这样所有只有一个选中层的旧路径都还能
    /// 照旧工作 —— 多选是附加能力，不是替代品。
    pub(in crate::bridge) fn selection_indices(&self) -> Vec<usize> {
        let ids = self.selection_ids.borrow().clone();
        let guard = self.session.borrow();
        let Some(session) = guard.as_ref() else {
            return Vec::new();
        };
        let mut out: Vec<usize> = ids
            .iter()
            .filter_map(|id| session.doc.layers.iter().position(|l| l.id == *id))
            .collect();
        out.sort_unstable();
        out.dedup();
        if out.is_empty() {
            let primary = *self.selected_layer();
            if primary >= 0 && (primary as usize) < session.doc.layers.len() {
                out.push(primary as usize);
            }
        }
        out
    }

    /// 把一组下标写回多选状态（内部统一走稳定 id），并发布给 QML。
    pub(in crate::bridge) fn set_selection_indices(mut self: Pin<&mut Self>, indices: &[usize]) {
        let ids: Vec<u32> = {
            let guard = self.session.borrow();
            match guard.as_ref() {
                Some(session) => indices
                    .iter()
                    .filter_map(|&i| session.doc.layers.get(i).map(|l| l.id))
                    .collect(),
                None => Vec::new(),
            }
        };
        *self.selection_ids.borrow_mut() = ids.clone();
        self.as_mut().publish_layer_selection(&ids);
    }

    /// 发布多选属性（`layerSelectionIds` / `selectedLayerCount` /
    /// `selectedGroupIds` / `panelSelectionIds`）。
    pub(in crate::bridge) fn publish_layer_selection(mut self: Pin<&mut Self>, ids: &[u32]) {
        fn json_of(values: &[u32]) -> QString {
            let body = values
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            QString::from(format!("[{body}]").as_str())
        }
        let view = self.selection_view(ids);
        // 画布 / 批量命令读完整成员集合；面板高亮读 `panel_layers` + `groups`。
        self.as_mut()
            .set_layer_selection_ids(json_of(ids));
        self.as_mut().set_selected_layer_count(ids.len() as i32);
        self.as_mut()
            .set_selected_group_ids(json_of(&view.groups));
        self.as_mut()
            .set_panel_selection_ids(json_of(&view.panel_layers));
        self.as_mut().set_selected_group_id(view.primary_group);
        if !view.groups.is_empty() {
            println!(
                "{{\"phase\":\"ui\",\"event\":\"group-focus\",\"id\":{},\"ids\":{},\"count\":{}}}",
                view.primary_group,
                json_of(&view.groups).to_string(),
                ids.len()
            );
        }
    }

    /// 当前整组选中的分组 id（`selected_group_ids` 的来源）。内部命令（导出、
    /// 复制、落点）用它，不再各自去解析 QML 属性。
    pub(in crate::bridge) fn selected_group_list(&self) -> Vec<u32> {
        self.selection_view(&self.selection_ids.borrow()).groups
    }

    /// 祖先链保护上限（防坏数据成环）。
    const GROUP_HOP_LIMIT: usize = 64;

    /// 把一个图层的全部祖先组收进 `out`（不含它自己所在的组之外的旁支）。
    fn ancestor_groups(
        doc: &editcore::Document,
        start: Option<editcore::GroupId>,
    ) -> Vec<editcore::GroupId> {
        let mut out = Vec::new();
        let mut cur = start;
        let mut hops = 0;
        while let Some(gid) = cur {
            out.push(gid);
            match doc.find_group(gid).and_then(|g| g.parent) {
                Some(parent) if hops < Self::GROUP_HOP_LIMIT => {
                    cur = Some(parent);
                    hops += 1;
                }
                _ => break,
            }
        }
        out
    }

    /// 显式组焦点里剔除「包含第 `index` 层」的组（Ctrl 摘掉某一层时调用）。
    fn focus_drop_containing(&self, index: usize) {
        let chain = {
            let guard = self.session.borrow();
            let Some(doc) = guard.as_ref().map(|s| &s.doc) else {
                return;
            };
            match doc.layers.get(index) {
                Some(layer) => Self::ancestor_groups(doc, layer.group),
                None => return,
            }
        };
        self.group_focus
            .borrow_mut()
            .retain(|gid| !chain.contains(gid));
    }

    /// 选择集的「面板视图」：哪些组算整组选中、哪些图层行要单独高亮。
    ///
    /// 文件夹语义（用户定稿）：组选中 = 成员全部进 `selection_ids`（画布并集
    /// 框、批量变换、删除都吃整组），但面板**只亮组标题行**，成员行不跟着亮。
    ///
    /// * 组「整组选中」的判据：全部非影子成员都在选择集里。≥2 成员的组直接
    ///   派生（Ctrl 逐个点满与点组行一致）；单成员组只有被显式点过（在
    ///   `group_focus` 里）才算，否则点一下它唯一的图层也会把组行点亮。
    /// * 只保留**最外层**：父组与子组同时满足时只算父组（选中文件夹不等于
    ///   再单独选中里面的子文件夹）。
    /// * `panel_layers` = 选择集里**不在任何选中组之内**的图层。
    ///
    /// 整份视图在选择变化时算一次（一趟图层遍历），面板每行只做哈希查表 ——
    /// 以前每行绑定里各自遍历祖先链、再在 QML 里另算一份「整组选中」集合，
    /// 大 PSD 上是几百行 × 每次点击的重复计算，而且两份真值会不同步。
    fn selection_view(&self, ids: &[u32]) -> SelectionView {
        let mut view = SelectionView {
            groups: Vec::new(),
            primary_group: -1,
            panel_layers: ids.to_vec(),
        };
        let guard = self.session.borrow();
        let Some(session) = guard.as_ref() else {
            return view;
        };
        let doc = &session.doc;
        if doc.groups.is_empty() {
            return view;
        }
        let picked: HashSet<u32> = ids.iter().copied().collect();

        // 每组：(非影子成员总数, 已进选择集的成员数)。一趟图层遍历沿祖先链累加。
        let mut counts: HashMap<u32, (usize, usize)> = HashMap::new();
        for layer in doc.layers.iter() {
            if layer.synthetic {
                continue;
            }
            let Some(start) = layer.group else {
                continue;
            };
            let hit = picked.contains(&layer.id);
            for gid in Self::ancestor_groups(doc, Some(start)) {
                let entry = counts.entry(gid).or_insert((0, 0));
                entry.0 += 1;
                if hit {
                    entry.1 += 1;
                }
            }
        }
        let is_full = |gid: u32| counts.get(&gid).is_some_and(|&(total, hit)| total > 0 && total == hit);

        // 显式点过的组按点击顺序排在前面；失效的（已删除 / 成员没全选）顺手剔除。
        let mut focus = self.group_focus.borrow().clone();
        focus.retain(|&gid| doc.find_group(gid).is_some() && is_full(gid));
        *self.group_focus.borrow_mut() = focus.clone();

        let mut groups: Vec<u32> = Vec::new();
        for &gid in &focus {
            if !groups.contains(&gid) {
                groups.push(gid);
            }
        }
        for group in &doc.groups {
            let derived = counts
                .get(&group.id)
                .is_some_and(|&(total, hit)| total >= 2 && total == hit);
            if derived && !groups.contains(&group.id) {
                groups.push(group.id);
            }
        }
        // 只留最外层：祖先也在列表里的组不再单独算。
        let all: HashSet<u32> = groups.iter().copied().collect();
        groups.retain(|&gid| {
            !Self::ancestor_groups(doc, doc.find_group(gid).and_then(|g| g.parent))
                .iter()
                .any(|a| all.contains(a))
        });

        if groups.is_empty() {
            return view;
        }
        // 主组：包含主选中层的最浅选中组（多组同时选中时「新建 / 复制 / 粘贴
        // 的落点」跟着它走）；主选中层不在任何选中组里时取第一个。
        let primary_id = doc
            .layers
            .get((*self.selected_layer()).max(0) as usize)
            .map(|l| l.id);
        let mut primary = None;
        if let Some(layer) = primary_id.and_then(|id| doc.layers.iter().find(|l| l.id == id)) {
            for gid in Self::ancestor_groups(doc, layer.group) {
                if groups.contains(&gid) {
                    primary = Some(gid);
                    break;
                }
            }
        }
        view.primary_group = primary
            .or_else(|| groups.first().copied())
            .map_or(-1, |gid| gid as i32);

        // 面板单独高亮的图层 = 选择集里不在任何选中组之内的那些。
        let selected: HashSet<u32> = groups.iter().copied().collect();
        view.panel_layers.clear();
        for &id in ids {
            let under_selected_group = doc
                .layers
                .iter()
                .find(|l| l.id == id)
                .map(|l| Self::ancestor_groups(doc, l.group).iter().any(|g| selected.contains(g)))
                .unwrap_or(false);
            if !under_selected_group {
                view.panel_layers.push(id);
            }
        }
        view.groups = groups;
        view
    }

    /// 图层增删 / 重排之后重新校准多选（同 id 的层可能已经消失）。
    /// 让多选集合跟上文档现状：剔除已消失的图层，并且**跟住主选中层**。
    ///
    /// 后半句很关键。改主选中层的路径不止 `select_layer_ex` 一条（画布点选、
    /// 剪贴板、上移/下移、脚本 `select-layer`），它们都只写 `selected_layer`。
    /// 如果这里只做「剔除失效 id」，多选集就会停在上一轮——于是紧接着的
    /// 删除 / 对齐 / 批量显隐会作用到**上一轮选的那几层**上（删错层）。
    /// 主选中层不在集合里 = 换了人，直接把集合收敛成它自己。
    pub(in crate::bridge) fn sync_layer_selection(mut self: Pin<&mut Self>) {
        let primary = *self.selected_layer();
        let (alive, primary_id) = {
            let guard = self.session.borrow();
            match guard.as_ref() {
                Some(session) => {
                    let alive: Vec<u32> = session.doc.layers.iter().map(|l| l.id).collect();
                    let pid = if primary >= 0 {
                        session.doc.layers.get(primary as usize).map(|l| l.id)
                    } else {
                        None
                    };
                    (alive, pid)
                }
                None => (Vec::new(), None),
            }
        };
        let mut ids = self.selection_ids.borrow_mut();
        ids.retain(|id| alive.contains(id));
        match primary_id {
            Some(pid) if !ids.contains(&pid) => {
                ids.clear();
                ids.push(pid);
            }
            Some(_) => {}
            None => ids.clear(),
        }
        let snapshot = ids.clone();
        drop(ids);
        self.as_mut().publish_layer_selection(&snapshot);
    }

    /// 单选 / Ctrl 切换 / Shift 连选。`index < 0` = 清空选中。
    pub fn select_layer_ex(mut self: Pin<&mut Self>, index: i32, mode: i32) {
        // 单选 = 用户的心智已经离开「组」这个整体，显式组焦点作废（派生来源
        // 仍然有效：逐个 Ctrl 点满一组照样点亮组行）。Ctrl / Shift 是在现有
        // 选择上做增减，焦点保留。
        if index < 0 || mode == 0 {
            self.group_focus.borrow_mut().clear();
        }
        if index < 0 {
            *self.selection_ids.borrow_mut() = Vec::new();
            self.as_mut().set_selected_layer(-1);
            self.as_mut().publish_layer_selection(&[]);
            return;
        }
        let Some(ix) = self.selected_guard(index) else {
            return;
        };
        let (len, prev) = {
            let guard = self.session.borrow();
            let len = guard.as_ref().map(|s| s.doc.layers.len()).unwrap_or(0);
            (len, *self.selected_layer())
        };
        match mode {
            SEL_TOGGLE => {
                let mut current: Vec<usize> = self.as_mut().selection_indices();
                if current.is_empty() {
                    current = vec![ix];
                } else if let Some(pos) = current.iter().position(|&i| i == ix) {
                    current.remove(pos);
                    // 摘掉的是某个被点过的组的成员 → 那个组不再整组选中。
                    self.focus_drop_containing(ix);
                } else {
                    current.push(ix);
                }
                // 取消掉的是主选中层时，把主选中层让给集合里剩下的最后一层。
                let primary = if current.contains(&ix) {
                    ix
                } else {
                    *current.last().unwrap_or(&ix)
                };
                self.as_mut().set_selected_layer(primary as i32);
                self.as_mut().set_selection_indices(&current);
            }
            SEL_ADD_PRIMARY => {
                // 画布 Ctrl+点：并进集合 + 当主选中层，只加不减。
                let mut current: Vec<usize> = self.as_mut().selection_indices();
                if !current.contains(&ix) {
                    current.push(ix);
                }
                current.sort_unstable();
                current.dedup();
                self.as_mut().set_selected_layer(index);
                self.as_mut().set_selection_indices(&current);
            }
            SEL_RANGE if prev >= 0 => {
                // Shift 连选：把「上次主选中 → 当前」的区间**并进**现有选择，
                // 而不是替换。用户连续 Shift 点 A→B→C 期望越点越多；替换会
                // 把上一轮锚点之前的 A 丢掉（用户报的「A 被重置成 B」）。
                let (a, b) = (prev as usize, ix);
                let (lo, hi) = (a.min(b), a.max(b));
                let mut current: Vec<usize> = self.as_mut().selection_indices();
                current.extend(lo..=hi.min(len.saturating_sub(1)));
                current.sort_unstable();
                current.dedup();
                self.as_mut().set_selected_layer(index);
                self.as_mut().set_selection_indices(&current);
            }
            _ => {
                self.as_mut().set_selected_layer(index);
                self.as_mut().set_selection_indices(&[ix]);
            }
        }
        println!(
            "{{\"phase\":\"ui\",\"event\":\"layer-select\",\"index\":{ix},\"mode\":{mode},\
             \"count\":{}}}",
            *self.selected_layer_count()
        );
    }

    /// 「新建 / 粘贴」的落点：返回 (插入下标, 应该挂进的组)。
    ///
    /// * 组整体选中 → 插到组内**最上面**（组标题行正下方），并挂进该组；
    /// * 选中某个图层 → 插到它**下方**（该层上移一位）；`inherit_layer_group`
    ///   决定是否沿用它的组归属（新建 / 粘贴单层都沿用 —— 组内复制粘贴要落在
    ///   同组；「复制不带走组」是复制侧把副本 `group` 清掉保证的，与此无关）；
    /// * 什么都没选 / 选的是背景 → 栈顶、顶层组（`layers[0]` 恒为背景，
    ///   `AddLayer` 会拒绝 0 号位，所以下标至少为 1）。
    ///
    /// 以前恒插栈顶，用户报「在中间新建图层，新层跑到整摞最上面」。
    pub(in crate::bridge) fn insert_anchor(
        &self,
        inherit_layer_group: bool,
    ) -> (usize, Option<editcore::GroupId>) {
        let guard = self.session.borrow();
        let Some(session) = guard.as_ref() else {
            return (usize::MAX, None);
        };
        let doc = &session.doc;
        let top = doc.layers.len();
        let gid = *self.selected_group_id();
        if gid > 0 && doc.find_group(gid as u32).is_some() {
            let members: Vec<usize> = doc
                .group_subtree_layers(gid as u32)
                .into_iter()
                .filter(|&i| doc.is_user_layer(i))
                .collect();
            return match members.last() {
                Some(&highest) => (highest.max(1), Some(gid as u32)),
                // 空组：新层进组，位置就落在组本来占的那一段（栈顶）。
                None => (top, Some(gid as u32)),
            };
        }
        let primary = *self.selected_layer();
        if primary > 0 && (primary as usize) < doc.layers.len() {
            let group = if inherit_layer_group {
                doc.layers[primary as usize].group
            } else {
                None
            };
            return (primary as usize, group);
        }
        (top, None)
    }

    /// 新建空图层（按当前选中位置插入并选中）。
    pub fn new_layer(mut self: Pin<&mut Self>) {
        let viewport = *self.viewport.borrow();
        let (at, group) = self.as_mut().insert_anchor(true);
        let result: Result<usize, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => session
                    .doc
                    .new_empty_layer_in(at, group)
                    .map_err(|e| e.to_string()),
            }
        };
        match result {
            Ok(ix) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                        s.dirty = true;
                    }
                }
                self.as_mut().set_selected_layer(ix as i32);
                self.as_mut().refresh_preview();
                self.as_mut().set_selection_indices(&[ix]);
                println!("{{\"phase\":\"ui\",\"event\":\"layer-new\",\"index\":{ix}}}");
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 复制选中的图层（多选时一次复制完，**一条历史**）。副本插到原件上方并偏移 8px。
    pub fn duplicate_selected_layer(mut self: Pin<&mut Self>) {
        let targets = self.as_mut().selection_indices();
        let viewport = *self.viewport.borrow();
        let result: Result<Vec<usize>, String> = {
            let mut guard = self.session.borrow_mut();
            let Some(session) = guard.as_mut() else {
                return;
            };
            match session.doc.duplicate_layers(&targets) {
                Ok(made) => {
                    session.dirty = true;
                    Ok(made)
                }
                Err(e) => Err(e.to_string()),
            }
        };
        match result {
            Ok(made) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                let primary = made.last().copied().unwrap_or(0);
                self.as_mut().set_selected_layer(primary as i32);
                self.as_mut().refresh_preview();
                self.as_mut().set_selection_indices(&made);
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"layer-duplicated\",\"count\":{}}}",
                    made.len()
                );
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 向下合并主选中层（多选时从最上面那层开始逐个向下合并）。
    pub fn merge_selected_down(mut self: Pin<&mut Self>) {
        let targets = self.as_mut().selection_indices();
        let Some(&top) = targets.last() else {
            return;
        };
        let viewport = *self.viewport.borrow();
        let result: Result<usize, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    if session
                        .doc
                        .layers
                        .get(top)
                        .map(|l| l.locked)
                        .unwrap_or(true)
                    {
                        Err("图层已锁定，先解锁再合并".into())
                    } else {
                        match session.doc.merge_down(top) {
                            Ok(at) => {
                                session.dirty = true;
                                Ok(at)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        };
        match result {
            Ok(at) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().set_selected_layer(at as i32);
                self.as_mut().refresh_preview();
                self.as_mut().set_selection_indices(&[at]);
                println!("{{\"phase\":\"ui\",\"event\":\"layer-merged-down\",\"at\":{at}}}");
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 合并当前选中的多个图层（PS 的「合并图层」）。
    ///
    /// 与「向下合并」的区别：这里只认**选中的那些**，不碰相邻层；结果落在
    /// 最高选中层的 z 位，名字 / 锁定沿用最高层。
    ///
    /// ★整组选中（`selected_group_id > 0`，即点了组行 / Ctrl 选满整组）时走
    /// `merge_group`：组就地变成一个普通图层（组标题行消失），而不是在组里
    /// 留一个合并层。否则用户看到「合并了，组还在，组里剩一层」，很困惑。
    pub fn merge_selected_layers(mut self: Pin<&mut Self>) {
        let selected = self.as_mut().selection_indices();
        let targets: Vec<usize> = selected.iter().copied().filter(|&i| i > 0).collect();
        if targets.len() < 2 {
            // ★要说清楚「为什么」：手上明明高亮着 2 行，点下去却没反应，最常见
            //   的原因就是其中一行是背景（多选集合里允许有它，但合并不吃它）。
            let message = if selected.len() > targets.len() {
                format!(
                    "背景层不参与合并：已选 {} 个图层，其中可合并的只有 {} 个，再选一个图层",
                    selected.len(),
                    targets.len()
                )
            } else {
                "合并需要选中两个以上的图层：Ctrl+点击图层行（画布上的图层也可以）多选".to_string()
            };
            self.as_mut().set_status(QString::from(message.as_str()));
            return;
        }
        // 整组选中判定：`selected_group_id` 由 Rust 从 group_focus + 选中集合
        // 派生。但要**额外要求选中集合恰好等于该组的整棵子树** —— 否则
        // 「选中整组 + 组外某层」时 focus 仍指向组（成员都在集合里），若走
        // merge_group 会悄悄丢掉组外那层。混合选择应走普通 merge_layers。
        let gid = *self.selected_group_id();
        let merge_group = gid > 0 && {
            let guard = self.session.borrow();
            guard
                .as_ref()
                .map(|s| {
                    if s.doc.find_group(gid as u32).is_none() {
                        return false;
                    }
                    let mut members = s.doc.group_subtree_layers(gid as u32);
                    members.retain(|&i| i > 0 && s.doc.is_user_layer(i));
                    members.sort_unstable();
                    members == targets // targets 已在上面过滤 i>0 且本身升序
                })
                .unwrap_or(false)
        };
        let viewport = *self.viewport.borrow();
        let result: Result<usize, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    if targets
                        .iter()
                        .any(|&i| session.doc.layers.get(i).map(|l| l.locked).unwrap_or(true))
                    {
                        Err("选中的图层里有锁定层，先解锁再合并".into())
                    } else {
                        let r = if merge_group {
                            session.doc.merge_group(gid as u32)
                        } else {
                            session.doc.merge_layers(&targets)
                        };
                        match r {
                            Ok(at) => {
                                session.dirty = true;
                                Ok(at)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        };
        match result {
            Ok(at) => {
                // 组已删除：清掉显式焦点，避免下一帧 derive_selected_group
                // 拿旧 gid 去派生（虽会自愈，但显式清更稳）。
                if merge_group {
                    self.group_focus.borrow_mut().clear();
                }
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().set_selected_layer(at as i32);
                self.as_mut().refresh_preview();
                self.as_mut().set_selection_indices(&[at]);
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"layers-merged\",\"at\":{at},\
                     \"count\":{},\"group\":{}}}",
                    targets.len(),
                    merge_group
                );
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 合并所有可见图层为一层（背景层保留垫底）。
    pub fn merge_visible_layers(mut self: Pin<&mut Self>) {
        let viewport = *self.viewport.borrow();
        let result: Result<usize, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => match session.doc.merge_visible() {
                    Ok(at) => {
                        session.dirty = true;
                        Ok(at)
                    }
                    Err(e) => Err(e.to_string()),
                },
            }
        };
        match result {
            Ok(at) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().set_selected_layer(at as i32);
                self.as_mut().refresh_preview();
                self.as_mut().set_selection_indices(&[at]);
                println!("{{\"phase\":\"ui\",\"event\":\"layers-merged-visible\",\"at\":{at}}}");
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 拼合图像：所有内容合进背景层。
    pub fn flatten_layers(mut self: Pin<&mut Self>) {
        let viewport = *self.viewport.borrow();
        let result: Result<(), String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => session
                    .doc
                    .flatten_stack()
                    .map_err(|e| e.to_string())
                    .map(|()| {
                        session.dirty = true;
                    }),
            }
        };
        match result {
            Ok(()) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().set_selected_layer(-1);
                self.as_mut().refresh_preview();
                self.as_mut().set_selection_indices(&[]);
                println!("{{\"phase\":\"ui\",\"event\":\"layers-flattened\"}}");
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 把选中的标记图层栅格化成位图（多选时逐个处理）。
    pub fn rasterize_selected_mark(mut self: Pin<&mut Self>) {
        let targets = self.as_mut().selection_indices();
        let viewport = *self.viewport.borrow();
        let result: Result<usize, String> = (|| {
            let mut guard = self.session.borrow_mut();
            let Some(session) = guard.as_mut() else {
                return Err("no document".into());
            };
            let mut done = 0usize;
            for &i in targets.iter().rev() {
                if session
                    .doc
                    .layers
                    .get(i)
                    .map(|l| l.is_mark())
                    .unwrap_or(false)
                {
                    match session.doc.rasterize_mark(i) {
                        Ok(_) => done += 1,
                        Err(e) => return Err(e.to_string()),
                    }
                }
            }
            if done == 0 {
                Err("选中的不是标记图层".into())
            } else {
                session.dirty = true;
                Ok(done)
            }
        })();
        match result {
            Ok(done) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().refresh_preview();
                self.as_mut().sync_layer_selection();
                println!("{{\"phase\":\"ui\",\"event\":\"mark-rasterized\",\"count\":{done}}}");
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 图层缩略图的 file:// URL（面板每行一张）。
    ///
    /// 走「按需生成 + 缓存」而不是塞进 `layers_json`：`layers_json` 每次
    /// refresh 都会重建（拖动帧也是），在里面缩图会把拖动拖死。这一版按
    /// (会话, 图层 id, `thumb_epoch`) 缓存：只有**图层位图内容**真的变了
    /// 才重出一张。增删 / 重排 / 显隐 / 不透明度 / 混合模式都不碰缩略图
    /// —— 否则删一个图层会把几百张缩略图同步重采样重写盘（删除卡顿）。
    /// 顺手把同一层的旧文件删掉，临时目录不会越堆越多。
    pub fn layer_thumb_url(self: Pin<&mut Self>, index: i32) -> QString {
        const THUMB_EDGE: u32 = 40;
        let (sid, lid, epoch) = {
            let guard = self.session.borrow();
            let Some(session) = guard.as_ref() else {
                return QString::default();
            };
            let Some(layer) = session.doc.layers.get(index.max(0) as usize) else {
                return QString::default();
            };
            (session.id, layer.id, session.doc.thumb_epoch)
        };
        let key = (sid, lid);
        if let Some((cached_epoch, url, _)) = self.thumb_cache.borrow().get(&key) {
            if *cached_epoch == epoch {
                return QString::from(url.as_str());
            }
        }
        // C6: while the stage-2 pre-rendered batch is being written, never
        // fall through to a synchronous full-resolution downscale here —
        // QML rebinds every row on thumbEpoch, which would turn the batched
        // work straight back into one 100-layer UI stall.
        if *self.thumbs_pending() {
            return QString::default();
        }
        let thumb = {
            // TODO(诊断): 临时面包屑，定位卡死冻结点后移除。
            println!("{{\"phase\":\"ui\",\"event\":\"breadcrumb\",\"at\":\"thumb-regen\",\"layer\":{index}}}");
            let guard = self.session.borrow();
            let Some(session) = guard.as_ref() else {
                return QString::default();
            };
            let Some(layer) = session.doc.layers.get(index.max(0) as usize) else {
                return QString::default();
            };
            layer.thumbnail(THUMB_EDGE)
        };
        let path = crate::bridge::temp_frames::temp_dir()
            .join(format!("imageedit-thumb-{sid}-{lid}-{epoch}.png"));
        let Ok(path) = crate::bridge::temp_frames::write_image_via(&path, |p| thumb.save(p)) else {
            return QString::default();
        };
        let url = file_url(&path);
        {
            let mut cache = self.thumb_cache.borrow_mut();
            if let Some((_, _, old_path)) = cache.get(&key) {
                if old_path != &path {
                    let _ = std::fs::remove_file(old_path);
                }
            }
            cache.insert(key, (epoch, url.clone(), path));
            // 图层多 + 反复编辑时别让缓存无限长（正常情况下就只有几十条）。
            if cache.len() > 512 {
                cache.clear();
            }
        }
        QString::from(url.as_str())
    }

    /// 对齐：参照框 = 选区（有的话）否则整幅画布。
    pub fn align_selected_layers(mut self: Pin<&mut Self>, edge: &QString) {
        let Some(edge) = editcore::AlignEdge::from_token(edge.to_string().as_str()) else {
            self.as_mut().set_status(QString::from("未知的对齐方式"));
            return;
        };
        self.as_mut()
            .align_or_distribute(|doc, targets, reference| {
                doc.align_layers(&targets, edge, reference)
            });
    }

    /// 分布：首尾不动，中间按中心等距铺开。
    pub fn distribute_selected_layers(mut self: Pin<&mut Self>, axis: &QString) {
        let Some(axis) = editcore::DistributeAxis::from_token(axis.to_string().as_str()) else {
            self.as_mut().set_status(QString::from("未知的分布方向"));
            return;
        };
        self.as_mut()
            .align_or_distribute(|doc, targets, _reference| doc.distribute_layers(&targets, axis));
    }

    /// 对齐 / 分布共用的执行 + 刷新外壳。
    fn align_or_distribute<F>(mut self: Pin<&mut Self>, run: F)
    where
        F: FnOnce(&mut editcore::Document, Vec<usize>, Rect) -> Result<(), editcore::EditError>,
    {
        let targets = self.as_mut().selection_indices();
        let viewport = *self.viewport.borrow();
        let result: Result<usize, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    // 参照框的取法（用户定的语义）：
                    //  · 选中两层以上 → 用**这些图层自己的并集包围盒**，也就是
                    //    「谁最靠边谁不动，其余靠过去」。以前一律按画布对齐，
                    //    两层挨在一起时会各自被推到画布边缘，完全不是想要的。
                    //  · 只有一层 → 沿用旧语义（有选区按选区，否则整幅画布）。
                    let reference = if targets.len() >= 2 {
                        union_bounds(&session.doc, &targets).unwrap_or_else(|| {
                            Rect::new(0, 0, session.doc.canvas.width, session.doc.canvas.height)
                        })
                    } else {
                        session
                            .doc
                            .selection
                            .as_ref()
                            .map(|s| s.base.bounds)
                            .filter(|b| b.width > 0 && b.height > 0)
                            .unwrap_or_else(|| {
                                Rect::new(0, 0, session.doc.canvas.width, session.doc.canvas.height)
                            })
                    };
                    match run(&mut session.doc, targets.clone(), reference) {
                        Ok(()) => {
                            session.dirty = true;
                            Ok(targets.len())
                        }
                        Err(e) => Err(e.to_string()),
                    }
                }
            }
        };
        match result {
            Ok(n) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().refresh_preview();
                self.as_mut().sync_layer_selection();
                println!("{{\"phase\":\"ui\",\"event\":\"layer-align\",\"count\":{n}}}");
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 批量显示 / 隐藏（一条历史）。
    pub fn set_selected_layers_visible(mut self: Pin<&mut Self>, visible: bool) {
        let targets = self.as_mut().selection_indices();
        let viewport = *self.viewport.borrow();
        let result: Result<(), String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    let mut ops = Vec::new();
                    for &i in &targets {
                        let Some(layer) = session.doc.layers.get(i) else {
                            continue;
                        };
                        if layer.visible != visible {
                            ops.push(editcore::EditOp::SetVisible {
                                index: i,
                                from: layer.visible,
                                to: visible,
                            });
                        }
                    }
                    if ops.is_empty() {
                        Ok(())
                    } else {
                        session
                            .doc
                            .execute(editcore::EditOp::Batch(ops))
                            .map_err(|e| e.to_string())
                            .map(|()| {
                                session.dirty = true;
                            })
                    }
                }
            }
        };
        match result {
            Ok(()) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().refresh_preview();
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 删除选中的所有图层（多选时一次删完，一条历史）。
    pub fn delete_selected_layers(mut self: Pin<&mut Self>) {
        let targets = self.as_mut().selection_indices();
        let viewport = *self.viewport.borrow();
        let result: Result<(usize, usize), String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    let mut ops = Vec::new();
                    let mut skipped = 0usize;
                    // 从高到低删，下标才不会在删除过程中错位。
                    for &i in targets.iter().rev() {
                        if i == 0 {
                            skipped += 1; // 背景层不支持删除，只能清空像素
                            continue;
                        }
                        let Some(layer) = session.doc.layers.get(i) else {
                            continue;
                        };
                        if layer.locked {
                            skipped += 1;
                            continue;
                        }
                        ops.push(editcore::EditOp::RemoveLayer {
                            index: i,
                            layer: layer.clone(),
                        });
                    }
                    if ops.is_empty() {
                        Ok((0, skipped))
                    } else {
                        let n = ops.len();
                        session
                            .doc
                            .execute(editcore::EditOp::Batch(ops))
                            .map_err(|e| e.to_string())
                            .map(|()| {
                                session.dirty = true;
                                (n, skipped)
                            })
                    }
                }
            }
        };
        match result {
            Ok((n, skipped)) if n > 0 => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().set_selected_layer(-1);
                self.as_mut().refresh_preview();
                self.as_mut().set_selection_indices(&[]);
                if skipped > 0 {
                    self.as_mut().set_status(QString::from(
                        format!("已删除 {n} 个图层，跳过 {skipped} 个锁定/背景图层").as_str(),
                    ));
                }
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"layers-deleted\",\"count\":{n},\"skipped\":{skipped}}}"
                );
            }
            Ok((_, skipped)) if skipped > 0 => {
                self.as_mut().set_status(QString::from(
                    format!("选中的 {skipped} 个图层不可删除（锁定或背景）").as_str(),
                ));
            }
            Ok(_) => {}
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 删除分组（组、子组与全部成员，一条历史）。空组也能删。
    pub fn delete_group(mut self: Pin<&mut Self>, group_id: i32) {
        if group_id <= 0 {
            return;
        }
        let viewport = *self.viewport.borrow();
        let result: Result<usize, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => match session.doc.delete_group(group_id as u32) {
                    Ok(n) => {
                        session.dirty = true;
                        Ok(n)
                    }
                    Err(editcore::EditError::GroupLocked) => {
                        Err("组内有锁定图层，先解锁再删除".into())
                    }
                    Err(e) => Err(e.to_string()),
                },
            }
        };
        match result {
            Ok(n) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().set_selected_layer(-1);
                self.as_mut().refresh_preview();
                self.as_mut().set_selection_indices(&[]);
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"group-deleted\",\"gid\":{group_id},\"layers\":{n}}}"
                );
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 选中图层整体上移 / 下移一格（保持相对顺序，一条历史）。
    pub fn move_selected_layers(mut self: Pin<&mut Self>, delta: i32) {
        if delta == 0 {
            return;
        }
        let targets = self.as_mut().selection_indices();
        if targets.is_empty() {
            return;
        }
        if targets.iter().any(|&i| self.layer_locked(i)) {
            self.as_mut()
                .set_status(QString::from("已锁定的图层不能调整顺序"));
            return;
        }
        let viewport = *self.viewport.borrow();
        let primary_id = {
            let guard = self.session.borrow();
            guard.as_ref().and_then(|s| {
                s.doc
                    .layers
                    .get(*self.selected_layer() as usize)
                    .map(|l| l.id)
            })
        };
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => match session.doc.shift_layers(&targets, delta) {
                    Ok(()) => {
                        session.dirty = true;
                        Ok(true)
                    }
                    Err(e) => Err(e.to_string()),
                },
            }
        };
        println!(
            "{{\"phase\":\"ui\",\"event\":\"layers-move\",\"delta\":{delta},\"count\":{},\"ok\":{}}}",
            targets.len(),
            result.is_ok()
        );
        if result.as_ref().ok().copied() == Some(true) {
            let new_primary = primary_id.and_then(|id| {
                let guard = self.session.borrow();
                guard
                    .as_ref()
                    .and_then(|s| s.doc.layers.iter().position(|l| l.id == id))
            });
            if let Some(ix) = new_primary {
                self.as_mut().set_selected_layer(ix as i32);
            }
        }
        self.as_mut().apply_layer_edit(viewport, result);
    }

    /// 选中图层整体置顶 / 置底（背景始终留在最底，一条历史）。
    pub fn move_selected_layers_to_edge(mut self: Pin<&mut Self>, to_top: bool) {
        let targets = self.as_mut().selection_indices();
        if targets.is_empty() {
            return;
        }
        if targets.iter().any(|&i| self.layer_locked(i)) {
            self.as_mut()
                .set_status(QString::from("已锁定的图层不能调整顺序"));
            return;
        }
        let viewport = *self.viewport.borrow();
        let primary_id = {
            let guard = self.session.borrow();
            guard.as_ref().and_then(|s| {
                s.doc
                    .layers
                    .get(*self.selected_layer() as usize)
                    .map(|l| l.id)
            })
        };
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => match session.doc.move_layers_to_edge(&targets, to_top) {
                    Ok(()) => {
                        session.dirty = true;
                        Ok(true)
                    }
                    Err(e) => Err(e.to_string()),
                },
            }
        };
        if result.as_ref().ok().copied() == Some(true) {
            let new_primary = primary_id.and_then(|id| {
                let guard = self.session.borrow();
                guard
                    .as_ref()
                    .and_then(|s| s.doc.layers.iter().position(|l| l.id == id))
            });
            if let Some(ix) = new_primary {
                self.as_mut().set_selected_layer(ix as i32);
            }
        }
        self.as_mut().apply_layer_edit(viewport, result);
    }

    /// 选中所有普通图层（不含背景）。
    pub fn select_all_layers(mut self: Pin<&mut Self>) {
        let n = {
            let guard = self.session.borrow();
            match guard.as_ref() {
                Some(session) => session.doc.layers.len(),
                None => 0,
            }
        };
        if n <= 1 {
            return;
        }
        let indices: Vec<usize> = (1..n).collect();
        self.as_mut().set_selected_layer((n - 1) as i32);
        self.as_mut().set_selection_indices(&indices);
    }
}

/// 一组图层在画布坐标里的并集包围盒（`None` = 没有一层的面积大于 0）。
///
/// 对齐/分布没有用 `Document` 的方法来做，因为这里只需要「读」几何：目标层
/// 可能被锁定（锁定层不动，但它的位置仍是有意义的参照）。
fn union_bounds(doc: &editcore::Document, indices: &[usize]) -> Option<Rect> {
    let (mut x0, mut y0) = (i32::MAX, i32::MAX);
    let (mut x1, mut y1) = (i32::MIN, i32::MIN);
    let mut any = false;
    for &i in indices {
        let Some(layer) = doc.layers.get(i) else {
            continue;
        };
        let b = layer.bounds();
        if b.width == 0 || b.height == 0 {
            continue;
        }
        any = true;
        x0 = x0.min(b.x);
        y0 = y0.min(b.y);
        x1 = x1.max(b.x + b.width as i32);
        y1 = y1.max(b.y + b.height as i32);
    }
    any.then(|| Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}
