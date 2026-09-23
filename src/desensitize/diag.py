"""启动诊断日志。

打包用的是 --windowed（无控制台），启动失败时用户只看到「双击没反应」——
没有控制台输出、没有弹窗、无从下手。这里把启动各步骤与关键环境信息写进
程序同级的「启动诊断.txt」，出问题让用户把这个文件发回来即可定位。

刻意不依赖第三方库和项目内其他模块：它要能在「什么都还没加载成功」的
阶段就可用。
"""
import os
import platform
import sys
import threading
import traceback
from datetime import datetime

FILENAME = '启动诊断.txt'
FALLBACK_SECONDS = 6.0   # 超过此时长仍未收到前端回报，判定界面卡住


def app_dir():
    """程序同级目录：打包后是 EXE 所在目录，开发时是项目根。

    与 webapp._app_dir 同理，不能用 sys._MEIPASS（退出即被清理）。
    """
    if getattr(sys, 'frozen', False):
        return os.path.dirname(os.path.abspath(sys.executable))
    return os.path.dirname(os.path.dirname(os.path.dirname(
        os.path.abspath(__file__))))


def _webview2_version():
    """已安装的 WebView2 运行时版本；未安装返回 None（仅 Windows）。"""
    if not sys.platform.startswith('win'):
        return None
    base = os.path.join(
        os.environ.get('ProgramFiles(x86)', r'C:\Program Files (x86)'),
        'Microsoft', 'EdgeWebView', 'Application')
    try:
        versions = [d for d in os.listdir(base) if d[:1].isdigit()]
        return max(versions) if versions else None
    except Exception:
        return None


def _dir_state(path):
    """返回 (是否存在, 是否可写, 说明)。"""
    if not os.path.isdir(path):
        return False, False, '不存在'
    if not os.access(path, os.W_OK):
        return True, False, '存在但不可写'
    return True, True, '正常'


def _human_size(n):
    for unit in ('B', 'KB', 'MB', 'GB'):
        if n < 1024 or unit == 'GB':
            return f'{n:.1f} {unit}'
        n /= 1024


class Diag:
    """启动诊断记录器：按步骤累积，最后一次性落盘。"""

    def __init__(self, path=None):
        self.path = path or os.path.join(app_dir(), FILENAME)
        self.lines = []
        self.failed = False
        self.reported = False     # 前端是否已回报初始化完成

    def arm_fallback(self, timeout=FALLBACK_SECONDS):
        """正常启动就不落盘，超时未收到前端回报才写文件。

        目的是「正常使用时一个文件都不留」：否则本机测试过一遍再打包分发，
        诊断文件里会带着运行者的路径信息一路发给别人。
        而一旦界面卡住（前端初始化没跑起来），文件照样会出现，
        排查能力不受影响。
        """
        timer = threading.Timer(timeout, self._dump_if_stuck)
        timer.daemon = True
        timer.start()

    def mark_reported(self):
        """前端已回报初始化完成 —— 一切正常，不留文件。"""
        self.reported = True

    def _dump_if_stuck(self):
        if self.reported:
            return
        self.lines += ['',
                       f'[警告] 前端在 {FALLBACK_SECONDS:.0f} 秒内未回报初始化结果，'
                       '界面可能一直空白。',
                       '        （若界面其实正常，可忽略本文件并删除）']
        self.dump()

    def begin(self, version=''):
        """写入头部信息。"""
        self.lines = [
            '=' * 56,
            '离线批量脱敏工具 · 启动诊断',
            '=' * 56,
            f'时间      : {datetime.now().strftime("%Y-%m-%d %H:%M:%S")}',
            f'程序目录  : {app_dir()}',
            f'运行方式  : {"打包运行" if getattr(sys, "frozen", False) else "源码运行"}',
            f'Python    : {platform.python_version()}',
            f'系统      : {platform.platform()}',
            f'版本      : {version or "(未记录)"}',
            '',
            '--- 启动步骤 ---',
        ]
        return self

    def step(self, name, ok=True, detail=''):
        """记录一个启动步骤。失败时标记整体状态并展开细节。"""
        if not ok:
            self.failed = True
        self.lines.append(f'[{"OK" if ok else "失败"}] {name}'
                          + (f'  -- {detail}' if detail else ''))
        return self

    def error(self, where, exc_text=''):
        """记录异常（带完整 traceback）。"""
        self.failed = True
        self.lines.append(f'[失败] {where}')
        for ln in (exc_text or traceback.format_exc()).rstrip().splitlines():
            self.lines.append('       ' + ln)
        return self

    def env(self, config_path='', internal_dir=''):
        """追加环境检查：这些是「我这儿行、别人那儿不行」时最该看的。"""
        wv2 = _webview2_version()
        wv2_txt = f'已安装，版本 {wv2}' if wv2 else (
            '未检测到（Windows 11 自带；LTSC/精简版可能缺失）'
            if sys.platform.startswith('win') else '非 Windows，跳过')
        cfg_ok, cfg_w, cfg_txt = _dir_state(os.path.dirname(config_path)
                                           or app_dir())
        log_ok, log_w, log_txt = _dir_state(os.path.join(app_dir(), 'logs'))
        rules_txt = ('已找到: ' + config_path) if config_path and os.path.exists(
            config_path) else f'未找到（应放到 {os.path.join(app_dir(), "config")}）'

        self.lines += [
            '',
            '--- 环境检查 ---',
            f'WebView2  : {wv2_txt}',
            f'config 目录: {cfg_txt}',
            f'logs 目录  : {log_txt}',
            f'映射表     : {rules_txt}',
        ]
        if internal_dir:
            if os.path.isdir(internal_dir):
                size = sum(os.path.getsize(os.path.join(r, f))
                           for r, _, fs in os.walk(internal_dir) for f in fs)
                self.lines.append(f'_internal  : 存在（{_human_size(size)}）')
            else:
                self.lines.append('_internal  : 不存在！产物被拆散了，'
                                  '必须整个文件夹一起拷贝/解压')
        self.lines += ['', '--- 结果 ---',
                       '启动过程中有失败项，详见上方。' if self.failed
                       else '启动成功。若界面异常，请把本文件发给开发者。']
        return self

    def dump(self):
        """写盘。写不了也不抛异常 —— 诊断本身不该成为新的故障点。"""
        try:
            with open(self.path, 'w', encoding='utf-8') as f:
                f.write('\n'.join(self.lines) + '\n')
            return self.path
        except Exception:
            return ''