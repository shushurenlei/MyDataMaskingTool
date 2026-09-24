#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""离线批量脱敏工具入口（pywebview 界面）。"""
import os
import sys
import traceback

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), 'src'))


def _fatal(msg):
    """启动失败时弹窗告知原因。

    打包用了 --windowed（无控制台），异常若只写到 stderr，用户看到的
    就是「双击没反应」，完全无从排查。Windows 下改用系统弹窗把原因摊开。
    """
    try:
        if sys.platform.startswith('win'):
            import ctypes
            ctypes.windll.user32.MessageBoxW(None, msg, '脱敏工具 - 启动失败', 0x10)
        else:
            sys.stderr.write(msg + '\n')
    except Exception:
        pass


if __name__ == '__main__':
    diag = None
    try:
        from desensitize.diag import Diag
        from desensitize.version import VERSION
        diag = Diag().begin(version=VERSION)
        diag.step('载入诊断模块')

        from desensitize.webapp import main
        diag.step('载入程序模块')

        main(diag)          # 正常返回说明窗口已关闭
        diag.step('窗口正常退出')
        diag.dump()
    except Exception:
        detail = traceback.format_exc()
        if diag is not None:
            diag.error('启动', detail)
            diag.env()
            log_path = diag.dump()
        else:
            log_path = ''
        _fatal('程序启动失败：\n\n' + detail
               + (f'\n\n诊断信息已写入：\n{log_path}' if log_path else '')
               + '\n\n若提示缺少 WebView2，请到微软官网搜索并安装 '
                 '"WebView2 Runtime"（Evergreen 版）后重试。')
        raise SystemExit(1)