# 数据库 Schema

SQLite 数据库 (`recopy.db`)，通过 SQLx 管理，使用 WAL 日志模式。

- 连接池：最大 5 个连接，空闲不关闭；`synchronous = NORMAL`（断电可能丢最后几次提交，不会损坏文件）
- 迁移文件：`src-tauri/migrations/`
- Rust 模块：`src-tauri/src/db/`（`mod.rs` 连接池初始化，`models.rs` 类型定义，`queries.rs` SQL 查询）

## 表关系

```
clipboard_items (id) ◄── item_thumbnails (item_id PK, FK)   一对一，缩略图
clipboard_items (id) ◄── item_groups (item_id, group_id) ──► groups (id)
settings (key)                                              独立键值表
```

---

## 表结构

### clipboard_items

剪贴板历史记录主表，存储所有复制过的内容。

| 字段 | 类型 | 约束 | 说明 |
|------|------|------|------|
| `id` | TEXT | PK, NOT NULL | UUID v4 主键 |
| `content_type` | TEXT | NOT NULL, CHECK | 内容类型：`plain_text` \| `rich_text` \| `image` \| `file` \| `link` |
| `plain_text` | TEXT | NOT NULL, DEFAULT `''` | 文本内容（图片类型时为空） |
| `rich_content` | BLOB | 可空 | 富文本 RTF/HTML 二进制数据 |
| `thumbnail` | BLOB | 可空 | 旧位置，新写入恒为空；尚未搬迁的旧行可能仍有数据，当前位置见 `item_thumbnails` |
| `image_path` | TEXT | 可空 | 原图文件路径（`app_data/images/YYYY-MM/{uuid}.png`） |
| `file_path` | TEXT | 可空 | 源文件路径（file 类型使用） |
| `file_name` | TEXT | NOT NULL, DEFAULT `''` | 显示用文件名 |
| `source_app` | TEXT | NOT NULL, DEFAULT `''` | 来源应用 Bundle ID（如 `com.apple.Safari`） |
| `source_app_name` | TEXT | NOT NULL, DEFAULT `''` | 来源应用显示名（如 `Safari`） |
| `content_size` | INTEGER | NOT NULL, DEFAULT `0` | 内容大小（字节） |
| `content_hash` | TEXT | NOT NULL | SHA-256 哈希，用于去重 |
| `is_favorited` | BOOLEAN | NOT NULL, DEFAULT `0` | 是否收藏 |
| `created_at` | TEXT | NOT NULL, DEFAULT `datetime('now')` | 创建时间（ISO 8601） |
| `updated_at` | TEXT | NOT NULL, DEFAULT `datetime('now')` | 更新时间（去重时会刷新） |
| `note_title` | TEXT | NOT NULL, DEFAULT `''` | 用户备注标题，参与搜索 |
| `file_kind` | TEXT | NOT NULL, DEFAULT `''` | 文件类型，采集时由 `clipboard::file_kind` 判定；空表示尚未判定 |
| `file_paths` | TEXT | 可空 | 一次复制多个文件时的全部路径（JSON 数组） |
| `snapshot_dir` | TEXT | 可空 | 临时文件副本所在目录（`app_data/files/` 下），随条目一起删除 |
| `pixel_hash` | TEXT | 可空 | 图片像素的哈希，同一张图换了封装格式也能去重 |
| `last_used_at` | TEXT | NOT NULL, DEFAULT `''` | 上次从 Recopy 粘贴或复制的时间，空表示没有；不影响列表顺序 |

**索引：**

| 索引名 | 字段 | 用途 |
|--------|------|------|
| `idx_clipboard_items_created_at` | `created_at DESC` | 初始索引，保留策略已不使用 |
| `idx_clipboard_items_content_type` | `content_type` | 按类型筛选 |
| `idx_clipboard_items_content_hash` | `content_hash` | 快速去重查找 |
| `idx_clipboard_items_is_favorited` | `is_favorited` | 收藏列表查询 |

列表排序、保留策略和去重用的复合索引见 `004`、`007`、`008` 迁移文件，图片筛选、副本目录和像素去重的索引见 `010`。

**旧数据补全：** 迁移 `010` 只加列。应用启动后，`backfill_file_kinds` 在后台按文件名补上 `file_kind`，不访问磁盘上的文件。

**去重机制：** 新内容进入时先计算 SHA-256 哈希，通过 `find_and_bump_by_hash` 查找是否已存在。若存在，只刷新 `updated_at` 到当前时间，不重复插入。

---

### item_thumbnails

缩略图单独存放，列表和搜索因此不必读过每行约 50 KB 的图片数据。

| 字段 | 类型 | 约束 | 说明 |
|------|------|------|------|
| `item_id` | TEXT | PK, FK → `clipboard_items.id`, ON DELETE CASCADE | 条目引用 |
| `data` | BLOB | NOT NULL | 400px 缩略图 PNG |

**旧数据搬迁：** 迁移 `009` 只建表。应用启动后，`move_inline_thumbnails` 在后台每批 100 行搬走旧列里的缩略图，中断后下次启动继续。读取时先查本表，再查旧列。

**整理文件：** 随后 `compact_if_fragmented` 在本次搬走 200 张以上，或空闲页达到 32 MB 且占 25% 以上时，执行一次 `VACUUM`。其间读取不受影响，写入会等待。

---

### groups

分组定义表，用于整理剪贴板条目（预留功能，暂未启用）。

| 字段 | 类型 | 约束 | 说明 |
|------|------|------|------|
| `id` | TEXT | PK, NOT NULL | UUID v4 主键 |
| `name` | TEXT | NOT NULL | 分组显示名 |
| `sort_order` | INTEGER | NOT NULL, DEFAULT `0` | 自定义排序位置 |
| `created_at` | TEXT | NOT NULL, DEFAULT `datetime('now')` | 创建时间 |

---

### item_groups

剪贴板条目与分组的多对多关联表。

| 字段 | 类型 | 约束 | 说明 |
|------|------|------|------|
| `item_id` | TEXT | PK, FK → `clipboard_items.id`, ON DELETE CASCADE | 条目引用 |
| `group_id` | TEXT | PK, FK → `groups.id`, ON DELETE CASCADE | 分组引用 |

**级联删除：** 当关联的条目或分组被删除时，本表对应行会通过外键约束自动删除。批量删除操作中也会在事务内显式清理。

---

### settings

应用设置表，键值对存储。

| 字段 | 类型 | 约束 | 说明 |
|------|------|------|------|
| `key` | TEXT | PK, NOT NULL | 设置项标识 |
| `value` | TEXT | NOT NULL | 设置值（统一存为字符串） |

**默认值（由迁移脚本插入）：**

| 键名 | 默认值 | 说明 |
|------|--------|------|
| `shortcut` | `CommandOrControl+Shift+V` | 全局快捷键 |
| `auto_start` | `false` | 开机自启 |
| `theme` | `dark` | 主题：`dark` \| `light` \| `system` |
| `language` | `system` | 语言：`en` \| `zh` \| `system` |
| `retention_policy` | `unlimited` | 保留策略：`unlimited` \| `days` \| `count` |
| `retention_days` | `0` | 保留天数（策略为 `days` 时生效），`updated_at` 和 `last_used_at` 都超过才清理 |
| `retention_count` | `0` | 保留条数（策略为 `count` 时生效） |
| `max_item_size_mb` | `10` | 单条最大体积限制（1–100 MB） |
| `close_on_blur` | `true` | 失焦时自动隐藏面板 |

**内部键：** `compact_pending` 不是用户设置。大批搬迁缩略图前写入，数据库压缩成功后删除；中途退出时，下次启动据此补做压缩。

**写入方式：** `set_setting` 使用 `INSERT ... ON CONFLICT(key) DO UPDATE` 实现原子 upsert。

---

## 事务

6 个函数使用显式事务保证多表操作的原子性：

| 函数 | 涉及表 | 用途 |
|------|--------|------|
| `insert_item` | `clipboard_items` + `item_thumbnails` | 插入记录 + 缩略图 |
| `move_inline_thumbnails` | `clipboard_items` + `item_thumbnails` | 分批搬迁旧缩略图 |
| `backfill_file_kinds` | `clipboard_items` | 补全旧记录的文件类型 |
| `delete_item` | `clipboard_items`（其余表级联） | 删除单条记录 |
| `clear_history` | `item_groups` + `clipboard_items` | 批量删除非收藏记录 |
| `cleanup_by_retention` | `item_groups` + `clipboard_items` | 按保留策略清理过期记录 |

**模式：** `pool.begin()` → `.execute(&mut *tx)` → `tx.commit()`。中途任何步骤失败，`tx` 被 drop 时自动回滚。

---

## Rust 类型映射

| Rust 类型 (`models.rs`) | 数据库列类型 | 备注 |
|--------------------------|-------------|------|
| `String` | TEXT | UUID、时间戳、枚举值 |
| `Option<String>` | TEXT（可空） | `image_path`、`file_path`、`file_name` |
| `Option<Vec<u8>>` | BLOB（可空） | `rich_content`；缩略图读取也用它，没有缩略图时 `item_thumbnails` 无对应行（`data` 本身 NOT NULL） |
| `i64` | INTEGER | `content_size` |
| `bool` | BOOLEAN (INTEGER 0/1) | `is_favorited` |
| `ContentType` enum | TEXT | 通过 `as_str()` / `from_str()` 序列化 |

---

## 迁移历史

| 文件 | 说明 |
|------|------|
| `001_init.sql` | 初始 schema：全部表、索引、FTS5 虚拟表、默认设置 |
| `002_add_link_type.sql` | `content_type` 增加 `link` |
| `003_theme_default_to_system.sql` | 默认主题改为跟随系统 |
| `004_performance_indexes.sql` | 列表排序复合索引 |
| `005_add_note_title.sql` | 增加 `note_title` |
| `006_remove_unused_fts.sql` | 移除不再使用的 `clipboard_fts` |
| `007_image_path_index.sql` | 图片路径索引 |
| `008_retention_and_dedup_indexes.sql` | 保留策略与去重索引 |
| `009_item_thumbnails.sql` | 新建 `item_thumbnails` |
| `010_file_metadata.sql` | 文件类型、多文件路径、副本目录和像素哈希 |
| `011_last_used_at.sql` | 增加 `last_used_at`，移除不再使用的保留策略索引 |
