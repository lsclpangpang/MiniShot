all: app

# 生成 build/MiniShot.app
app:
	./build-app.sh

# 运行单元测试（长截图对齐与拼接）
test:
	swift test

# 复制到“应用程序”并打开
install: app
	-osascript -e 'quit app "MiniShot"'
	rm -rf /Applications/MiniShot.app
	cp -R build/MiniShot.app /Applications/
	open /Applications/MiniShot.app

icon:
	python3 scripts/make_icon.py

# Windows Rust 交叉类型检查（在 macOS 上检查 Win32 目标）
win-check:
	cargo check --manifest-path windows/Cargo.toml --workspace --target x86_64-pc-windows-msvc

# Windows Rust 单元测试（运行主机侧跨平台 crate 测试）
win-test:
	cargo test --manifest-path windows/Cargo.toml --workspace

clean:
	rm -rf build .build

.PHONY: all app test install icon win-check win-test clean
