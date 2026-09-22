#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""离线批量脱敏工具入口（pywebview 界面）。"""
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), 'src'))

from desensitize.webapp import main

if __name__ == '__main__':
    main()
