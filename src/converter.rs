use std::sync::OnceLock;

use zhconv::{get_builtin_tables, zhconv, Variant, ZhConverter, ZhConverterBuilder};

use crate::config::TargetVariant;

/// Curated Taiwan Traditional regional vocabulary supplement (OpenCC TWPhrases style) layered on top
/// of MediaWiki's high-precision zh-TW conversion tables in a single Aho-Corasick pass.
/// This gives accurate Taiwan software/daily vocabulary (`專案/預設/記憶體/資料庫/程式碼`) without
/// `zhconv`'s upstream `opencc-tw` flattening bug that turns `面` into `麵` (`後麵`).
const TW_PHRASE_OVERLAY: &[(&str, &str)] = &[
    // Core software & development terms
    ("项目", "專案"),
    ("默认", "預設"),
    ("内存", "記憶體"),
    ("显存", "顯示記憶體"),
    ("闪存", "快閃記憶體"),
    ("软件", "軟體"),
    ("硬件", "硬體"),
    ("固件", "韌體"),
    ("中间件", "中介軟體"),
    ("数据库", "資料庫"),
    ("数据", "資料"),
    ("信息", "資訊"),
    ("代码", "程式碼"),
    ("源代码", "原始碼"),
    ("源码", "原始碼"),
    ("程序", "程式"),
    ("应用程序", "應用程式"),
    ("操作系统", "作業系統"),
    ("接口", "介面"),
    ("界面", "介面"),
    ("服务器", "伺服器"),
    ("客户端", "用戶端"),
    ("浏览器", "瀏覽器"),
    ("网络", "網路"),
    ("互联网", "網際網路"),
    ("局域网", "區域網路"),
    ("带宽", "頻寬"),
    ("宽带", "寬頻"),
    ("文件", "檔案"),
    ("文件夹", "資料夾"),
    ("文档", "文件"),
    ("配置文件", "設定檔"),
    ("日志", "日誌"),
    ("缓存", "快取"),
    ("线程", "執行緒"),
    ("多线程", "多執行緒"),
    ("进程", "行程"),
    ("协程", "協程"),
    ("对象", "物件"),
    ("面向对象", "物件導向"),
    ("变量", "變數"),
    ("环境变量", "環境變數"),
    ("常量", "常數"),
    ("函数", "函式"),
    ("回调函数", "回呼函式"),
    ("回调", "回呼"),
    ("数组", "陣列"),
    ("字符串", "字串"),
    ("字符", "字元"),
    ("字节", "位元組"),
    ("比特", "位元"),
    ("指针", "指標"),
    ("布尔", "布林"),
    ("哈希", "雜湊"),
    ("队列", "佇列"),
    ("消息队列", "訊息佇列"),
    ("堆栈", "堆疊"),
    ("算法", "演算法"),
    ("正则表达式", "正規表示式"),
    ("表达式", "運算式"),
    ("宏", "巨集"),
    ("插件", "外掛"),
    ("扩展", "擴充"),
    ("模块", "模組"),
    ("组件", "元件"),
    ("调试", "除錯"),
    ("断点", "中斷點"),
    ("并发", "並行"),
    ("异步", "非同步"),
    ("兼容", "相容"),
    ("兼容性", "相容性"),
    ("优化", "最佳化"),
    ("性能", "效能"),
    ("集群", "叢集"),
    ("分布式", "分散式"),
    ("网关", "閘道"),
    ("负载均衡", "負載平衡"),
    ("镜像", "映像檔"),
    ("虚拟机", "虛擬機"),
    ("控制台", "主控台"),
    ("终端", "終端機"),
    ("命令行", "命令列"),
    ("脚本", "腳本"),
    ("快捷键", "快捷鍵"),
    ("剪贴板", "剪貼簿"),
    ("光标", "游標"),
    ("鼠标", "滑鼠"),
    ("键盘", "鍵盤"),
    ("屏幕", "螢幕"),
    ("显示器", "顯示器"),
    ("分辨率", "解析度"),
    ("硬盘", "硬碟"),
    ("固态硬盘", "固態硬碟"),
    ("优盘", "隨身碟"),
    ("显卡", "顯示卡"),
    ("主板", "主機板"),
    ("芯片", "晶片"),
    ("菜单", "選單"),
    ("弹窗", "彈出視窗"),
    ("窗口", "視窗"),
    ("选项卡", "分頁"),
    ("标签页", "分頁"),
    ("滚动条", "捲軸"),
    ("复选框", "核取方塊"),
    ("单选框", "選項按鈕"),
    ("下拉框", "下拉選單"),
    ("输入框", "輸入框"),
    ("账号", "帳號"),
    ("登录", "登入"),
    ("注销", "登出"),
    ("证书", "憑證"),
    ("密钥", "金鑰"),
    ("公钥", "公鑰"),
    ("私钥", "私鑰"),
    ("令牌", "權杖"),
    ("激活", "啟用"),
    ("加载", "載入"),
    ("刷新", "重新整理"),
    ("崩溃", "當機"),
    ("死机", "當機"),
    ("重启", "重新啟動"),
    ("卸载", "解除安裝"),
    ("打印", "列印"),
    ("打印机", "印表機"),
    ("视频", "影片"),
    ("音频", "音訊"),
    ("链接", "連結"),
    ("超链接", "超連結"),
    ("人工智能", "人工智慧"),
    ("机器学习", "機器學習"),
    ("深度学习", "深度學習"),
    ("大模型", "大型模型"),
    // Common everyday Mainland -> Taiwan vocabulary
    ("支持", "支援"),
    ("质量", "品質"),
    ("水平", "水準"),
    ("通过", "透過"),
    ("反馈", "回饋"),
    ("博客", "部落格"),
    ("社区", "社群"),
    ("联系", "聯繫"),
    ("用户", "使用者"),
    ("手机", "手機"),
    ("移动设备", "行動裝置"),
    ("短信", "簡訊"),
    ("二维码", "QR 碼"),
    ("搜索", "搜尋"),
    ("搜索引擎", "搜尋引擎"),
    ("截图", "截圖"),
    ("录屏", "螢幕錄影"),
    ("网盘", "雲端硬碟"),
    ("云盘", "雲端硬碟"),
    // Guard common disambiguations explicitly
    ("后面", "後面"),
    ("前面", "前面"),
    ("里面", "裡面"),
    ("外面", "外面"),
    ("页面", "頁面"),
    ("方面", "方面"),
    ("下面", "下面"),
    ("上面", "上面"),
    ("面条", "麵條"),
    ("头发", "頭髮"),
    ("皇后", "皇后"),
    ("干干净净", "乾乾淨淨"),
];

static ZH_TW_CONVERTER: OnceLock<ZhConverter> = OnceLock::new();

fn tw_converter() -> &'static ZhConverter {
    ZH_TW_CONVERTER.get_or_init(|| {
        ZhConverterBuilder::new()
            .target(Variant::ZhTW)
            .tables(get_builtin_tables(Variant::ZhTW))
            .conv_pairs(TW_PHRASE_OVERLAY.iter().copied())
            .build()
    })
}

/// Returns true if the text contains at least one CJK Unified Ideograph or CJK compatibility ideograph.
pub fn contains_cjk(text: &str) -> bool {
    text.chars().any(is_cjk_char)
}

#[inline]
pub fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF   // CJK Unified Ideographs Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xF900..=0xFAFF // CJK Compatibility Ideographs
        | 0x20000..=0x2A6DF // Extension B
        | 0x2A700..=0x2B73F // Extension C
        | 0x2B740..=0x2B81F // Extension D
        | 0x2B820..=0x2CEAF // Extension E
        | 0x2CEB0..=0x2EBEF // Extension F
        | 0x30000..=0x3134F // Extension G
    )
}

/// Converts Simplified Chinese text into the selected Traditional Chinese variant.
/// Fast-paths pure ASCII/non-CJK strings with zero conversion overhead.
pub fn convert_to_traditional(text: &str, target: TargetVariant) -> String {
    if text.is_empty() || !contains_cjk(text) {
        return text.to_string();
    }
    match target {
        TargetVariant::ZhTw => tw_converter().convert(text),
        TargetVariant::ZhHant => zhconv(text, Variant::ZhHant),
        TargetVariant::ZhHk => zhconv(text, Variant::ZhHK),
    }
}

/// Converts text and returns `Some(converted)` only if conversion actually changed the string.
pub fn convert_if_changed(text: &str, target: TargetVariant) -> Option<String> {
    if text.is_empty() || !contains_cjk(text) {
        return None;
    }
    let converted = convert_to_traditional(text, target);
    if converted != text {
        Some(converted)
    } else {
        None
    }
}

/// Warm up the lazy zhconv automaton at startup so the first real conversion is sub-millisecond.
pub fn warmup(target: TargetVariant) {
    let _ = convert_to_traditional("软件默认项目测试", target);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_taiwan_traditional_vocabulary() {
        let input = "这个项目的软件默认配置需要检查内存使用情况，头发和皇后在后面，页面和界面里面没有面条";
        let out = convert_to_traditional(input, TargetVariant::ZhTw);
        assert!(out.contains("專案"), "expected 專案, got: {out}");
        assert!(out.contains("軟體"), "expected 軟體, got: {out}");
        assert!(out.contains("預設"), "expected 預設, got: {out}");
        assert!(out.contains("記憶體"), "expected 記憶體, got: {out}");
        assert!(out.contains("頭髮"), "expected 頭髮, got: {out}");
        assert!(out.contains("皇后"), "expected 皇后, got: {out}");
        assert!(out.contains("後面"), "expected 後面, got: {out}");
        assert!(out.contains("頁面"), "expected 頁面, got: {out}");
        assert!(out.contains("介面"), "expected 介面, got: {out}");
        assert!(out.contains("裡面"), "expected 裡面, got: {out}");
        assert!(out.contains("麵條"), "expected 麵條, got: {out}");
    }

    #[test]
    fn converts_general_traditional_characters() {
        let input = "软件默认项目测试，头发和皇后在后面";
        let out = convert_to_traditional(input, TargetVariant::ZhHant);
        assert!(out.contains("軟件"), "expected 軟件, got: {out}");
        assert!(out.contains("默認"), "expected 默認, got: {out}");
        assert!(out.contains("項目"), "expected 項目, got: {out}");
        assert!(out.contains("頭髮"), "expected 頭髮, got: {out}");
        assert!(out.contains("皇后"), "expected 皇后, got: {out}");
        assert!(out.contains("後面"), "expected 後面, got: {out}");
    }

    #[test]
    fn preserves_ascii_code_unchanged() {
        let code = "git commit -m \"fix: handle null pointer\" && cargo test --release";
        assert!(convert_if_changed(code, TargetVariant::ZhTw).is_none());
        assert_eq!(convert_to_traditional(code, TargetVariant::ZhTw), code);
    }

    #[test]
    fn preserves_mixed_code_and_converts_chinese() {
        let input = "请帮我修复 src/main.rs 中的默认内存泄漏问题并优化数据库接口性能";
        let out = convert_to_traditional(input, TargetVariant::ZhTw);
        assert!(out.contains("src/main.rs"));
        assert!(out.contains("請幫我修復"));
        assert!(out.contains("預設"));
        assert!(out.contains("記憶體"));
        assert!(out.contains("資料庫"));
        assert!(out.contains("介面"));
        assert!(out.contains("效能"));
    }

    #[test]
    fn already_traditional_returns_none_for_if_changed() {
        let trad = "請幫我檢查這個專案的預設軟體設定";
        assert!(convert_if_changed(trad, TargetVariant::ZhTw).is_none());
    }
}
