"""pywebview 桌面界面：现代 HTML/JS 前端 + Python 核心文档处理。

架构：前端内联 HTML/CSS/JS（无 CDN，全程离线）通过 pywebview JS API
调用 Python 后端；文档解析替换仍走 engine/batch/processors，能力不变。
打包仍可 PyInstaller 单 EXE，pywebview 跨平台（mac WebKit / Win WebView2）。
"""
import json
import os
import subprocess
import sys
import threading
from datetime import datetime

import webview

from .batch import process_batch
from .engine import Engine
from .logger import Logger
from .mapping import (BANK_COLUMNS, COMPANY_COLUMNS, OTHER_COLUMNS, TABLES,
                      load_config, rows_to_engine_rules)


def _base_dir():
    """资源根（config 所在）：打包后 _MEIPASS，开发时项目根。"""
    return getattr(sys, '_MEIPASS', os.path.abspath(
        os.path.join(os.path.dirname(__file__), '..', '..')))


def _app_dir():
    """程序同级目录：打包后是 EXE 所在目录，开发时是项目根。

    注意不能用 sys._MEIPASS —— 那是 PyInstaller 的临时解包目录，
    程序退出即被清理，写进去的日志会丢。
    """
    if getattr(sys, 'frozen', False):
        return os.path.dirname(os.path.abspath(sys.executable))
    return os.path.abspath(os.path.join(os.path.dirname(__file__), '..', '..'))


def _config_dir():
    """映射配置目录：程序同级 config/。"""
    return os.path.join(_app_dir(), 'config')


def _logs_dir():
    """历史日志目录：程序同级 logs/。"""
    return os.path.join(_app_dir(), 'logs')


def _ensure_dirs():
    """启动时预建 config/ 与 logs/ 两个目录。

    都在程序同级：config 给用户放映射表（映射表不随包分发），
    logs 存每次脱敏的日志。提前建好，用户把 rules.json 丢进去即可，
    不必自己动手建目录。建不了（目录只读等）不阻断启动，
    相关操作届时会各自报错。
    """
    for d in (_config_dir(), _logs_dir()):
        try:
            os.makedirs(d, exist_ok=True)
        except Exception:
            pass


def _dlg(name):
    """取文件对话框类型常量（'OPEN' / 'SAVE' / 'FOLDER'）。

    pywebview 6 起旧的 OPEN_DIALOG / SAVE_DIALOG / FOLDER_DIALOG 已弃用，
    调用会打印警告且未来版本将移除，改用 FileDialog 枚举。
    这里优先用新 API，并退回旧名以兼容 5.x。
    """
    enum = getattr(webview, 'FileDialog', None)
    if enum is not None and hasattr(enum, name):
        return getattr(enum, name)
    return getattr(webview, f'{name}_DIALOG')


def _default_rules_path():
    """默认映射配置：优先取「程序同级 config/rules.json」。

    内审场景下映射表含真实公司名，不宜进代码仓库或随安装包分发，
    因此把程序同级的配置放在首位 —— 用户单独放一份即可。
    找不到再回落到打包时内置的那份（开发环境下两者是同一路径）。
    """
    external = os.path.join(_config_dir(), 'rules.json')
    if os.path.exists(external):
        return external
    return os.path.join(_base_dir(), 'config', 'rules.json')


def _web_index_path():
    """前端 HTML 路径：与本文件同级的 web/index.html。"""
    base = getattr(sys, '_MEIPASS', os.path.dirname(os.path.abspath(__file__)))
    return os.path.join(base, 'web', 'index.html')


def _last_config_path():
    d = os.path.expanduser('~/.desensitize')
    os.makedirs(d, exist_ok=True)
    return os.path.join(d, 'last.json')


def _load_last():
    try:
        with open(_last_config_path(), encoding='utf-8') as f:
            return json.load(f).get('rules_path')
    except Exception:
        return None


def _save_last(path):
    try:
        with open(_last_config_path(), 'w', encoding='utf-8') as f:
            json.dump({'rules_path': path}, f)
    except Exception:
        pass


class Api:
    """暴露给前端 JS 调用的接口（window.pywebview.api.xxx）。"""

    def __init__(self):
        # 三类映射表分开存：公司 / 银行账户 / 其他信息
        self.tables = {k: [] for k in TABLES}
        self.pan_alias_code = {}   # 泛称→代表代号，随配置加载
        self.engine = None
        self.logger = None
        self._window = None
        self._diag = None

    def set_window(self, w):
        self._window = w

    def set_diag(self, diag):
        self._diag = diag

    def report_ready(self, detail=''):
        """前端初始化完成后回报，写进诊断日志。

        与「前端页面加载完成」这条区分开看：只有后者、没有本条，说明 JS
        起来了但 api 调用不通；两条都有才是真的正常。远程排查时这一步
        能直接区分故障在哪一半。
        """
        if self._diag:
            self._diag.mark_reported()      # 一切正常 → 不产生诊断文件
        return True

    # ---- 映射 ----
    def get_default_rules_path(self):
        """默认映射配置路径：上次用过且仍然存在的优先，否则回落默认位置。

        上次的路径可能已失效（文件被删/挪走、U 盘拔了、换机器拷过去），
        不校验就会一直指向一个不存在的文件，用户看到映射表始终是空的。
        """
        last = _load_last()
        if last and os.path.exists(last):
            return last
        return _default_rules_path()

    def load_rules(self, path):
        """加载映射配置。文件不存在时返回 error + hint，由前端决定提示方式。"""
        if not path or not os.path.exists(path):
            return {
                'error': f'映射配置文件不存在: {path}',
                'hint': (f'未找到映射配置。把 rules.json 放到 {_config_dir()} 后重启即可；'
                         f'也可点「选择文件」加载别处的配置，'
                         f'或直接在下方表格录入后点「保存配置」新建一份。'),
            }
        try:
            self.tables, self.pan_alias_code = load_config(path)
        except Exception as e:
            return {'error': str(e)}
        _save_last(path)
        return {'tables': self.tables,
                'counts': {k: len(v) for k, v in self.tables.items()}}

    def save_config(self, path, tables_json):
        """保存三类映射表；tables_json 为 {'rows':[...], 'banks':[...], 'others':[...]}。"""
        try:
            incoming = (json.loads(tables_json) if isinstance(tables_json, str)
                        else tables_json) or {}
        except Exception as e:
            return {'error': f'数据格式错误: {e}'}
        tables = {k: list(incoming.get(k) or []) for k in TABLES}
        payload = {
            'version': 5,
            'columns': {'rows': [c[1] for c in COMPANY_COLUMNS],
                        'banks': [c[1] for c in BANK_COLUMNS],
                        'others': [c[1] for c in OTHER_COLUMNS]},
            'match_mode': 'substring_case_insensitive',
            'ordering': 'alias_length_desc',
            'pan_alias_code': self.pan_alias_code,
            'rows': tables['rows'],
            'banks': tables['banks'],
            'others': tables['others'],
            'rules': rows_to_engine_rules(tables['rows'], self.pan_alias_code,
                                          tables['banks'], tables['others']),
        }
        try:
            # 打包后的程序同级没有 config 目录（映射表不随包分发），
            # 用户第一次录完映射点保存时得把目录建出来，否则直接报错。
            parent = os.path.dirname(os.path.abspath(path))
            if parent:
                os.makedirs(parent, exist_ok=True)
            with open(path, 'w', encoding='utf-8') as f:
                json.dump(payload, f, ensure_ascii=False, indent=2)
        except Exception as e:
            return {'error': str(e)}
        self.tables = tables
        _save_last(path)
        return {'ok': True}

    # ---- 文件对话框 ----
    @staticmethod
    def _pick_result(r):
        """统一处理对话框返回：list/tuple 取首个，str 直接用，否则空。"""
        if isinstance(r, (list, tuple)):
            return r[0] if r else ''
        return r if isinstance(r, str) and r else ''

    def pick_open_json(self):
        r = self._window.create_file_dialog(
            _dlg('OPEN'), file_types=['JSON (*.json)'])
        return self._pick_result(r)

    def pick_open_doc(self):
        r = self._window.create_file_dialog(
            _dlg('OPEN'),
            file_types=['Documents (*.docx;*.xlsx;*.pdf;*.txt)'])
        return self._pick_result(r)

    def pick_dir(self):
        r = self._window.create_file_dialog(_dlg('FOLDER'))
        return self._pick_result(r)

    def pick_save_json(self):
        r = self._window.create_file_dialog(
            _dlg('SAVE'), save_filename='rules.json',
            file_types=['JSON (*.json)'])
        return self._pick_result(r)

    def pick_save_csv(self):
        r = self._window.create_file_dialog(
            _dlg('SAVE'), save_filename='处理日志.csv',
            file_types=['CSV (*.csv)'])
        return self._pick_result(r)

    # ---- 批量脱敏 ----
    def start_desensitize(self, input_path, output_dir):
        self.engine = Engine(rows_to_engine_rules(
            self.tables['rows'], self.pan_alias_code,
            self.tables['banks'], self.tables['others']))
        self.logger = Logger()
        started = datetime.now()   # 本次运行的时间戳，用作日志文件名

        def cb(done, total, f):
            rec = self.logger.records[-1] if self.logger.records else None
            self._window.evaluate_js(
                f"window.onProgress({done},{total},"
                f"{json.dumps(rec, ensure_ascii=False)})")

        def work():
            error = ''
            try:
                process_batch(input_path, output_dir, self.engine,
                              self.logger, progress_cb=cb)
            except Exception as e:
                error = f'{type(e).__name__}: {e}'
            # 无论整批是否中断，已产生的记录都落盘（失败时更要留痕）
            summary = self.logger.summary()
            summary['log_path'] = self._save_log(started)
            if error:
                summary['error'] = error
            handler = 'onFail' if error else 'onDone'
            self._window.evaluate_js(
                f"window.{handler}(" +
                json.dumps(summary, ensure_ascii=False) + ")")

        threading.Thread(target=work, daemon=True).start()
        return {'started': True}

    def _save_log(self, started):
        """把本次日志落到 程序同级/logs/年月日_时分秒.csv，返回路径。

        目录不可写等异常不应影响脱敏结果，故吞掉异常返回空串，
        由前端提示「日志保存失败」。
        """
        if not self.logger or not self.logger.records:
            return ''
        try:
            os.makedirs(_logs_dir(), exist_ok=True)
            base = started.strftime('%Y%m%d_%H%M%S')
            path = os.path.join(_logs_dir(), base + '.csv')
            seq = 1
            while os.path.exists(path):   # 同一秒内重复运行也不覆盖
                path = os.path.join(_logs_dir(), f'{base}_{seq}.csv')
                seq += 1
            self.logger.export(path)
            return path
        except Exception:
            return ''

    def open_logs_dir(self):
        """在系统文件管理器中打开日志目录，便于查看历史日志。"""
        path = _logs_dir()
        try:
            os.makedirs(path, exist_ok=True)
            if sys.platform.startswith('win'):
                os.startfile(path)
            elif sys.platform == 'darwin':
                subprocess.Popen(['open', path])
            else:
                subprocess.Popen(['xdg-open', path])
        except Exception:
            return ''
        return path

    def export_logs(self, path):
        if self.logger and self.logger.records:
            try:
                self.logger.export(path)
                return True
            except Exception:
                return False
        return False


def main(diag=None):
    _ensure_dirs()          # 预建 config/ 与 logs/，用户放映射表即可
    if diag:
        diag.step('创建运行目录',
                  detail=', '.join(f'{d}={"OK" if os.path.isdir(d) else "失败"}'
                                   for d in (_config_dir(), _logs_dir())))
    api = Api()
    api.set_diag(diag)
    window = webview.create_window(
        '离线批量脱敏工具', _web_index_path(), js_api=api,
        width=1120, height=820, min_size=(900, 640))
    api.set_window(window)
    if diag:
        diag.step('创建窗口', ok=os.path.exists(_web_index_path()),
                  detail=f'前端页面 {_web_index_path()}')

    # 前端只靠 pywebviewready 事件不可靠：api 若在脚本执行前就已注入，
    # 事件早在监听之前派发完，页面会一直空着。这里在页面加载完成后
    # 由 Python 侧主动推一次初始化，与前端自身的判断互为双保险。
    # 注意处理器必须返回 None —— pywebview 会把返回值收进 set，
    # 返回 dict 之类的不可哈希对象会直接抛 TypeError。
    def _push_init():
        if diag:
            diag.step('前端页面加载完成')
            # _internal 只有打包后才存在，源码运行时不检查以免误导
            internal = (os.path.dirname(_web_index_path())
                        if getattr(sys, 'frozen', False) else '')
            diag.env(config_path=_default_rules_path(), internal_dir=internal)
            # 不立即落盘：等前端回报，一切正常就不留文件
            diag.arm_fallback()
        try:
            window.evaluate_js('window.initApp && window.initApp()')
        except Exception:
            pass

    window.events.loaded += _push_init
    webview.start()
