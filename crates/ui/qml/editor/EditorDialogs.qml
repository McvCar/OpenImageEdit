import QtQuick
import QtQuick.Dialogs

// 冷启动优化：`import QtQuick.Dialogs` 会连带载入
// Qt6QuickDialogs2 / QuickDialogs2QuickImpl / QuickTemplates2 / Qt6Network
// 等约 6MB 的 DLL，而编辑器 99% 的启动根本不打开文件对话框。
// 这几个 FileDialog 因此单独放在本文件里，由 EditorContent 的 Loader
// 在第一次需要对话框时才实例化（实例化时才解析 import、才加载插件）。
Item {
    id: dlgRoot
    visible: false

    // EditorContent 根对象，用于与主界面交互（目前只做引用占位）。
    property var host: null

    // 任一对对话框变为可见：主界面据此打点/自动退出（测试用）。
    signal dialogShown()
    signal openAccepted(url fileUrl)
    signal saveAccepted(url fileUrl)
    signal psdSaveAccepted(url fileUrl)

    function openOpen() {
        openDialog.open()
    }

    function openSave() {
        saveDialog.open()
    }

    // 「另存为 PSD…」：普通图片（或任何非 PSD 文档）也能把当前图层栈写成
    // 一份 PSD。过滤器锁死 Photoshop、后缀固定 .psd，不依赖原生对话框的
    // 默认后缀行为；分组是编辑器元数据，写进 PSD 会展开成平级图层。
    function openPsd(url) {
        if (url && url.length > 0)
            psdSaveDialog.currentFile = url
        psdSaveDialog.open()
    }

    // `selectedNameFilter` 只在对话框打开期间有效，缺属性时静默退化为 png。
    function currentFilter() {
        try {
            return String(saveDialog.selectedNameFilter || "")
        } catch (e) {
            return ""
        }
    }

    FileDialog {
        id: openDialog
        title: "打开图片"
        nameFilters: [
            "图片文件 (*.jpg *.jpeg *.jfif *.png *.gif *.bmp *.tif *.tiff *.webp *.tga *.dds *.ico *.qoi *.pbm *.pgm *.ppm *.pnm *.hdr *.psd)",
            "所有文件 (*)"
        ]
        onAccepted: dlgRoot.openAccepted(selectedFile)
        onVisibleChanged: if (visible)
            dlgRoot.dialogShown()
    }

    FileDialog {
        id: saveDialog
        title: "另存为"
        fileMode: FileDialog.SaveFile
        // 不写死 defaultSuffix：老写法固定 "png"，选了「Photoshop (*.psd)」
        // 再输入不带扩展名的文件名，Qt 仍会补成 .png —— 用户以为存了 PSD，
        // 实际写出去的是 PNG。后缀改为按当前选中的文件类型推导。
        defaultSuffix: ""
        nameFilters: ["Photoshop (*.psd)", "PNG (*.png)", "JPEG (*.jpg)", "WebP (*.webp)", "TIFF (*.tiff)", "BMP (*.bmp)", "TGA (*.tga)", "QOI (*.qoi)", "ICO (*.ico)"]
        onAccepted: dlgRoot.saveAccepted(selectedFile)
    }

    FileDialog {
        id: psdSaveDialog
        title: "另存为 PSD"
        fileMode: FileDialog.SaveFile
        defaultSuffix: "psd"
        nameFilters: ["Photoshop (*.psd)"]
        onAccepted: dlgRoot.psdSaveAccepted(selectedFile)
    }
}
