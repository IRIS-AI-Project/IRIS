#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <commctrl.h>
#include <shobjidl.h>
#include <shellapi.h>
#include <wrl.h>
#include <WebView2.h>
#include <algorithm>
#include <cmath>
#include <cwctype>
#include <string>
#include <string_view>
#include <vector>

#pragma comment(lib, "comctl32")
#pragma comment(lib, "ole32")
#pragma comment(lib, "shell32")
#pragma comment(lib, "advapi32")
#pragma comment(lib, "user32")
#pragma comment(lib, "gdi32")
#pragma comment(lib, "version")
#pragma comment(linker, "/EXPORT:Attach=_Attach")
#pragma comment(linker, "/EXPORT:Shortcuts=_Shortcuts")
#pragma comment(linker, "/EXPORT:Result=_Result")
#pragma comment(linker, "/EXPORT:Active=_Active")

namespace {
using Microsoft::WRL::Callback;
using Microsoft::WRL::ComPtr;
constexpr auto origin = L"https://iris-installer.local/";
constexpr auto entry = L"https://iris-installer.local/installer-runtime.html";
constexpr UINT_PTR timerId = 0x1789;
constexpr UINT actionMessage = WM_APP + 0x178;
constexpr UINT fallbackMessage = WM_APP + 0x179;
constexpr int frameWidth = 960;
constexpr int frameHeight = 580;

struct StackItem { StackItem* next; wchar_t text[1]; };
struct Session {
    HWND wizard{};
    HWND overlay{};
    HWND option{};
    LONG_PTR style{};
    RECT bounds{};
    ComPtr<ICoreWebView2Environment> environment;
    ComPtr<ICoreWebView2Controller> controller;
    ComPtr<ICoreWebView2> web;
    std::wstring page, webRoot, installDir, requestedDir, installedVersion;
    unsigned long long requiredBytes{};
    bool bridgeReady{}, ready{}, failed{}, installing{}, removing{}, installRequested{}, removeRequested{};
    bool advanced{}, completed{}, selectDesktop{}, selectStart = true, deleteData{}, comInitialized{}, browsePending{};
    int progress = -1;
    ULONGLONG retryUntil{}, launchDeadline{};
};
Session session;

std::wstring pop(StackItem** stack) {
    auto item = *stack;
    if (!item) return {};
    std::wstring value(item->text);
    *stack = item->next;
    GlobalFree(item);
    return value;
}

void push(StackItem** stack, int capacity, const wchar_t* value) {
    auto item = static_cast<StackItem*>(GlobalAlloc(GPTR, sizeof(StackItem) + capacity * sizeof(wchar_t)));
    if (!item) return;
    lstrcpynW(item->text, value, capacity);
    item->next = *stack;
    *stack = item;
}

std::wstring json(std::wstring_view value) {
    std::wstring result = L"\"";
    for (wchar_t ch : value) {
        if (ch == L'"' || ch == L'\\') result += L'\\';
        if (ch == L'\r') result += L"\\r";
        else if (ch == L'\n') result += L"\\n";
        else if (ch == L'\t') result += L"\\t";
        else if (ch >= 32) result += ch;
    }
    return result + L'"';
}

void post(const std::wstring& data) {
    if (session.bridgeReady && session.web) session.web->PostWebMessageAsJson(data.c_str());
}

std::wstring validDirectory(std::wstring_view raw) {
    if (raw.size() < 3 || raw.size() >= MAX_PATH - 40 || !iswalpha(raw[0]) ||
        raw[1] != L':' || raw[2] != L'\\' ||
        raw.find_first_of(L"\"<>|*?\r\n\t") != std::wstring_view::npos ||
        raw.find(L':', 2) != std::wstring_view::npos) return {};
    wchar_t path[MAX_PATH]{};
    const auto count = GetFullPathNameW(std::wstring(raw).c_str(), ARRAYSIZE(path), path, nullptr);
    if (!count || count >= ARRAYSIZE(path) || count <= 3) return {};
    return path;
}

unsigned long long freeSpace(const std::wstring& path) {
    if (path.size() < 3) return 0;
    ULARGE_INTEGER available{};
    GetDiskFreeSpaceExW(path.substr(0, 3).c_str(), &available, nullptr, nullptr);
    return available.QuadPart;
}

void disk(const std::wstring& path) {
    post(L"{\"type\":\"disk\",\"path\":" + json(path) +
         L",\"freeBytes\":" + std::to_wstring(freeSpace(path)) + L"}");
}

void scenario(std::wstring_view value) {
    post(L"{\"type\":\"scenario\",\"value\":" + json(value) + L"}");
}

std::wstring currentVersion() {
    wchar_t value[128]{};
    DWORD bytes = sizeof(value);
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Iris",
                     L"DisplayVersion", RRF_RT_REG_SZ, nullptr, value, &bytes) == ERROR_SUCCESS) return value;
    return {};
}

void state() {
    const auto mode = session.removing ? L"uninstall" : session.installedVersion.empty() ? L"normal" : L"upgrade";
    post(L"{\"type\":\"state\",\"mode\":" + json(mode) + L",\"path\":" + json(session.installDir) +
         L",\"intro\":" + (session.page == L"welcome" ? L"true" : L"false") +
         L",\"installedVersion\":" + json(session.installedVersion) +
         L",\"requiredBytes\":" + std::to_wstring(session.requiredBytes) +
         L",\"freeBytes\":" + std::to_wstring(freeSpace(session.installDir)) + L"}");
}

void outcome(bool success) {
    post(success ? L"{\"type\":\"result\",\"success\":true}" : L"{\"type\":\"result\",\"success\":false}");
}

void chooseFolder() {
    ComPtr<IFileOpenDialog> dialog;
    if (FAILED(CoCreateInstance(CLSID_FileOpenDialog, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&dialog)))) return;
    FILEOPENDIALOGOPTIONS flags{};
    dialog->GetOptions(&flags);
    dialog->SetOptions(flags | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
    if (FAILED(dialog->Show(session.wizard))) return;
    ComPtr<IShellItem> item;
    if (FAILED(dialog->GetResult(&item))) return;
    PWSTR selected = nullptr;
    if (SUCCEEDED(item->GetDisplayName(SIGDN_FILESYSPATH, &selected))) {
        if (const auto path = validDirectory(selected); !path.empty()) disk(path);
        CoTaskMemFree(selected);
    }
}

struct AppCheck { std::wstring image; bool close; bool found; };
BOOL CALLBACK appWindow(HWND window, LPARAM context) {
    auto& check = *reinterpret_cast<AppCheck*>(context);
    DWORD pid{};
    GetWindowThreadProcessId(window, &pid);
    if (!pid || pid == GetCurrentProcessId()) return TRUE;
    const auto process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!process) return TRUE;
    wchar_t path[MAX_PATH]{};
    DWORD count = ARRAYSIZE(path);
    const auto matches = QueryFullProcessImageNameW(process, 0, path, &count) &&
                         _wcsicmp(path, check.image.c_str()) == 0;
    CloseHandle(process);
    if (!matches) return TRUE;
    check.found = true;
    if (check.close) PostMessageW(window, WM_CLOSE, 0, 0);
    return check.close;
}

bool irisIsOpen(bool close = false) {
    AppCheck check{session.installDir + L"\\neuroasist-desktop.exe", close, false};
    if (!session.installDir.empty()) EnumWindows(appWindow, reinterpret_cast<LPARAM>(&check));
    return check.found;
}

void next() {
    const auto button = GetDlgItem(session.wizard, IDOK);
    if (button && IsWindowEnabled(button))
        PostMessageW(session.wizard, WM_COMMAND, MAKEWPARAM(IDOK, BN_CLICKED), reinterpret_cast<LPARAM>(button));
}

BOOL CALLBACK findProgress(HWND window, LPARAM output) {
    wchar_t name[32]{};
    if (GetClassNameW(window, name, ARRAYSIZE(name)) && wcscmp(name, PROGRESS_CLASSW) == 0) {
        *reinterpret_cast<HWND*>(output) = window;
        return FALSE;
    }
    return TRUE;
}
void drive() {
    if (!session.ready) return;
    if (session.overlay) SetWindowPos(session.overlay, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    if (session.browsePending) {
        session.browsePending = false;
        chooseFolder();
    }
    if (session.retryUntil) {
        if (!irisIsOpen()) {
            session.retryUntil = 0;
            scenario(L"normal");
        } else if (GetTickCount64() >= session.retryUntil) {
            session.retryUntil = 0;
            scenario(L"process-running");
        }
    }
    const bool choices = session.page == L"welcome" || session.page == L"maintenance" || session.page == L"directory";
    if (!session.advanced && ((choices && session.installRequested) || (session.page == L"uninstall" && session.removeRequested))) {
        if (session.page == L"maintenance" && session.option && IsWindowEnabled(session.option))
            SendMessageW(session.option, BM_CLICK, 0, 0);
        if (session.page == L"uninstall" && session.option)
            SendMessageW(session.option, BM_SETCHECK, session.deleteData ? BST_CHECKED : BST_UNCHECKED, 0);
        if (session.page == L"directory" && session.option) {
            SetWindowTextW(session.option, session.requestedDir.c_str());
            PostMessageW(GetParent(session.option), WM_COMMAND, MAKEWPARAM(GetDlgCtrlID(session.option), EN_CHANGE),
                         reinterpret_cast<LPARAM>(session.option));
        }
        if (IsWindowEnabled(GetDlgItem(session.wizard, IDOK))) {
            session.advanced = true;
            next();
        }
    }
    if (!session.installing) return;
    HWND control{};
    EnumChildWindows(session.wizard, findProgress, reinterpret_cast<LPARAM>(&control));
    if (!control) return;
    PBRANGE range{};
    SendMessageW(control, PBM_GETRANGE, TRUE, reinterpret_cast<LPARAM>(&range));
    const int current = static_cast<int>(SendMessageW(control, PBM_GETPOS, 0, 0));
    const int span = range.iHigh - range.iLow;
    if (span <= 0) return;
    const int percent = std::clamp(MulDiv(current - range.iLow, 100, span), 0, 99);
    if (percent != session.progress) {
        session.progress = percent;
        post(L"{\"type\":\"progress\",\"value\":" + std::to_wstring(percent) + L"}");
    }
    if (!session.advanced && current == range.iHigh && IsWindowEnabled(GetDlgItem(session.wizard, IDOK))) {
        session.advanced = true;
        next();
    }
}

std::vector<std::wstring> lines(const std::wstring& message) {
    std::vector<std::wstring> fields;
    std::size_t start = 0;
    for (auto end = message.find(L'\n'); end != std::wstring::npos; end = message.find(L'\n', start)) {
        fields.push_back(message.substr(start, end - start));
        start = end + 1;
    }
    fields.push_back(message.substr(start));
    return fields;
}

void resize() {
    RECT rect{};
    GetClientRect(session.wizard, &rect);
    if (session.overlay) MoveWindow(session.overlay, 0, 0, rect.right, rect.bottom, TRUE);
    if (session.controller) session.controller->put_Bounds(rect);
}

void shape(int width, int height, int radius) {
    POINT outline[132]{};
    for (int corner = 0; corner < 4; ++corner) {
        const POINT center{corner < 2 ? width - radius : radius,
                           corner == 0 || corner == 3 ? radius : height - radius};
        for (int i = 0; i <= 32; ++i) {
            const double angle = (corner - 1 + i / 32.0) * 1.5707963267949;
            const auto term = [radius](double n) {
                return static_cast<LONG>(std::lround(radius * std::copysign(std::pow(std::abs(n), 0.5), n)));
            };
            outline[corner * 33 + i] = {center.x + term(std::cos(angle)), center.y + term(std::sin(angle))};
        }
    }
    HRGN region = CreatePolygonRgn(outline, ARRAYSIZE(outline), WINDING);
    if (region && !SetWindowRgn(session.wizard, region, TRUE)) DeleteObject(region);
}

void resizeFrame(bool center) {
    MONITORINFO monitor{sizeof(MONITORINFO)};
    if (!GetMonitorInfoW(MonitorFromWindow(session.wizard, MONITOR_DEFAULTTONEAREST), &monitor)) return;
    const auto work = monitor.rcWork;
    const auto dpi = std::max(96, static_cast<int>(GetDpiForWindow(session.wizard)));
    const int scale = std::min({dpi, MulDiv(work.right - work.left, 96, frameWidth),
                                MulDiv(work.bottom - work.top, 96, frameHeight)});
    const int width = MulDiv(frameWidth, scale, 96);
    const int height = MulDiv(frameHeight, scale, 96);
    SetWindowPos(session.wizard, nullptr, work.left + (work.right - work.left - width) / 2,
                 work.top + (work.bottom - work.top - height) / 2, width, height,
                 SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | (center ? 0 : SWP_NOMOVE));
    shape(width, height, MulDiv(46, scale, 96));
    if (session.controller) session.controller->put_ZoomFactor(static_cast<double>(scale) / dpi);
    resize();
}

void fallback();

void action(const std::wstring& message) {
    if (message.size() > 1024) return;
    const auto fields = lines(message);
    const auto& verb = fields.front();
    if (session.failed) return;
    if (verb == L"ready" && fields.size() == 1 && !session.bridgeReady) {
        session.bridgeReady = true;
        state();
        return;
    }
    if (verb == L"present" && fields.size() == 1 && session.bridgeReady && !session.ready) {
        const auto style = GetWindowLongPtrW(session.wizard, GWL_STYLE);
        SetWindowLongPtrW(session.wizard, GWL_STYLE, (style | WS_CLIPCHILDREN) & ~(WS_CAPTION | WS_THICKFRAME));
        resizeFrame(true);
        if (!SetWindowPos(session.overlay, HWND_TOP, 0, 0, 0, 0,
                         SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW) ||
            FAILED(session.controller->put_IsVisible(TRUE))) {
            fallback();
            return;
        }
        session.ready = true;
        ShowWindow(session.wizard, SW_SHOW);
        session.controller->NotifyParentWindowPositionChanged();
        post(L"{\"type\":\"shown\"}");
        if (session.completed) outcome(true);
        session.controller->MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        return;
    }
    if (!session.ready) return;
    if (verb == L"close" && fields.size() == 1) {
        if (session.completed) {
            if (session.option) SendMessageW(session.option, BM_SETCHECK, BST_UNCHECKED, 0);
            next();
        } else if (!session.installing) PostMessageW(session.wizard, WM_CLOSE, 0, 0);
    } else if (verb == L"minimize" && fields.size() == 1) {
        ShowWindow(session.wizard, SW_MINIMIZE);
    } else if (verb == L"drag" && fields.size() == 1) {
        POINT p{};
        GetCursorPos(&p);
        ReleaseCapture();
        PostMessageW(session.wizard, WM_NCLBUTTONDOWN, HTCAPTION, MAKELPARAM(p.x, p.y));
    } else if (verb == L"browse" && fields.size() == 1 && !session.installRequested && !session.removing) {
        session.browsePending = true;
        PostMessageW(session.wizard, actionMessage, 0, 0);
    } else if (verb == L"select-path" && fields.size() == 2 && !session.installRequested && !session.removing) {
        if (const auto path = validDirectory(fields[1]); !path.empty()) disk(path);
    } else if (verb == L"install" && fields.size() == 4 && !session.installRequested && !session.removing) {
        const auto path = validDirectory(fields[1]);
        if (path.empty()) { outcome(false); return; }
        if (freeSpace(path) < session.requiredBytes) { scenario(L"low-disk"); return; }
        if (irisIsOpen()) { scenario(L"process-running"); return; }
        session.requestedDir = path;
        session.selectDesktop = fields[2] == L"1";
        session.selectStart = fields[3] == L"1";
        session.installRequested = true;
        PostMessageW(session.wizard, actionMessage, 0, 0);
    } else if (verb == L"uninstall" && fields.size() == 2 && session.page == L"uninstall" && !session.removeRequested) {
        if (fields[1] != L"0" && fields[1] != L"1") return;
        session.deleteData = fields[1] == L"1";
        session.removeRequested = true;
        PostMessageW(session.wizard, actionMessage, 0, 0);
    } else if (verb == L"retry" && fields.size() == 1 && !session.installing) {
        irisIsOpen(true);
        session.retryUntil = GetTickCount64() + 5000;
    } else if (verb == L"launch" && fields.size() == 1 && session.page == L"completed") {
        if (session.option) SendMessageW(session.option, BM_SETCHECK, BST_CHECKED, 0);
        next();
    } else if (verb == L"open-folder" && fields.size() == 1 && session.page == L"completed") {
        ShellExecuteW(session.wizard, L"open", session.installDir.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
    }
}

void fallback() {
    if (!session.wizard || session.failed) return;
    session.bridgeReady = false;
    session.ready = false;
    session.failed = true;
    KillTimer(session.wizard, timerId);
    if (session.controller) session.controller->Close();
    session.controller.Reset();
    session.web.Reset();
    if (session.overlay) DestroyWindow(session.overlay);
    session.overlay = nullptr;
    const auto visibleStyle = GetWindowLongPtrW(session.wizard, GWL_STYLE);
    SetWindowLongPtrW(session.wizard, GWL_STYLE,
        (session.style & ~WS_VISIBLE) | (visibleStyle & WS_VISIBLE));
    SetWindowRgn(session.wizard, nullptr, FALSE);
    SetWindowPos(session.wizard, nullptr, session.bounds.left, session.bounds.top,
                 session.bounds.right - session.bounds.left, session.bounds.bottom - session.bounds.top,
                 SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    PostMessageW(session.wizard, fallbackMessage, 0, 0);
}

LRESULT CALLBACK wizardProc(HWND window, UINT msg, WPARAM wp, LPARAM lp, UINT_PTR id, DWORD_PTR) {
    // NSIS requests its first show after the page's show callback returns.
    // Keep that request from making the outer dialog visible during startup.
    if (msg == WM_WINDOWPOSCHANGING && !session.ready && !session.failed) {
        reinterpret_cast<WINDOWPOS*>(lp)->flags &= ~SWP_SHOWWINDOW;
    }
    if (msg == fallbackMessage) {
        if (!IsWindowVisible(window)) ShowWindow(window, SW_SHOW);
        return 0;
    }
    if ((msg == WM_TIMER && wp == timerId) || msg == actionMessage) {
        if (!session.ready && GetTickCount64() >= session.launchDeadline) fallback();
        else drive();
        return 0;
    }
    if (msg == WM_SIZE) {
        resize();
        if (session.ready && session.controller) session.controller->put_IsVisible(wp != SIZE_MINIMIZED);
    }
    if (msg == WM_MOVE && session.controller) session.controller->NotifyParentWindowPositionChanged();
    if (msg == WM_DPICHANGED && session.ready) resizeFrame(false);
    if (msg == WM_NCDESTROY) {
        RemoveWindowSubclass(window, wizardProc, id);
        KillTimer(window, timerId);
        auto result = DefSubclassProc(window, msg, wp, lp);
        if (session.controller) session.controller->Close();
        const bool uninitialize = session.comInitialized;
        session = Session{};
        if (uninitialize) CoUninitialize();
        return result;
    }
    return DefSubclassProc(window, msg, wp, lp);
}

HRESULT attachController(ICoreWebView2Controller* controller) {
    if (!session.wizard || !session.overlay || !controller) return E_FAIL;
    session.controller = controller;
    if (FAILED(controller->get_CoreWebView2(&session.web))) return E_FAIL;
    auto& web = session.web;
    ComPtr<ICoreWebView2_3> mapping;
    if (FAILED(web.As(&mapping)) || FAILED(mapping->SetVirtualHostNameToFolderMapping(
            L"iris-installer.local", session.webRoot.c_str(), COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY))) return E_FAIL;
    ComPtr<ICoreWebView2Controller2> transparent;
    if (SUCCEEDED(session.controller.As(&transparent))) transparent->put_DefaultBackgroundColor({0, 0, 0, 0});
    ComPtr<ICoreWebView2Settings> settings;
    if (SUCCEEDED(web->get_Settings(&settings))) {
        settings->put_AreDefaultContextMenusEnabled(FALSE);
        settings->put_AreDevToolsEnabled(FALSE);
        settings->put_AreHostObjectsAllowed(FALSE);
        settings->put_IsStatusBarEnabled(FALSE);
        settings->put_IsZoomControlEnabled(FALSE);
        ComPtr<ICoreWebView2Settings3> keyboard;
        if (SUCCEEDED(settings.As(&keyboard))) keyboard->put_AreBrowserAcceleratorKeysEnabled(FALSE);
    }
    EventRegistrationToken token{};
    web->add_NavigationStarting(Callback<ICoreWebView2NavigationStartingEventHandler>(
        [](ICoreWebView2*, ICoreWebView2NavigationStartingEventArgs* args) -> HRESULT {
            LPWSTR uri = nullptr;
            if (SUCCEEDED(args->get_Uri(&uri))) {
                if (!uri || wcscmp(uri, entry) != 0) args->put_Cancel(TRUE);
                CoTaskMemFree(uri);
            }
            return S_OK;
        }).Get(), &token);
    web->add_NewWindowRequested(Callback<ICoreWebView2NewWindowRequestedEventHandler>(
        [](ICoreWebView2*, ICoreWebView2NewWindowRequestedEventArgs* args) -> HRESULT {
            args->put_Handled(TRUE);
            LPWSTR uri = nullptr;
            BOOL userInitiated = FALSE;
            args->get_IsUserInitiated(&userInitiated);
            if (userInitiated && SUCCEEDED(args->get_Uri(&uri)) && uri) {
                constexpr std::wstring_view repo = L"https://github.com/bad1and/NeuroAsist";
                std::wstring_view address(uri);
                if (address == repo || address.substr(0, repo.size() + 1) == std::wstring(repo) + L"/")
                    ShellExecuteW(session.wizard, L"open", uri, nullptr, nullptr, SW_SHOWNORMAL);
                CoTaskMemFree(uri);
            }
            return S_OK;
        }).Get(), &token);
    web->AddWebResourceRequestedFilter(L"*", COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
    web->add_WebResourceRequested(Callback<ICoreWebView2WebResourceRequestedEventHandler>(
        [](ICoreWebView2*, ICoreWebView2WebResourceRequestedEventArgs* args) -> HRESULT {
            ComPtr<ICoreWebView2WebResourceRequest> request;
            LPWSTR uri = nullptr;
            if (SUCCEEDED(args->get_Request(&request)) && SUCCEEDED(request->get_Uri(&uri))) {
                if (!uri || std::wstring_view(uri).substr(0, wcslen(origin)) != origin) {
                    ComPtr<ICoreWebView2WebResourceResponse> blocked;
                    if (SUCCEEDED(session.environment->CreateWebResourceResponse(nullptr, 403, L"Forbidden", L"", &blocked)))
                        args->put_Response(blocked.Get());
                }
                CoTaskMemFree(uri);
            }
            return S_OK;
        }).Get(), &token);
    web->add_WebMessageReceived(Callback<ICoreWebView2WebMessageReceivedEventHandler>(
        [](ICoreWebView2*, ICoreWebView2WebMessageReceivedEventArgs* args) -> HRESULT {
            LPWSTR source = nullptr, value = nullptr;
            if (SUCCEEDED(args->get_Source(&source)) && source && wcscmp(source, entry) == 0 &&
                SUCCEEDED(args->TryGetWebMessageAsString(&value)) && value) action(value);
            CoTaskMemFree(value);
            CoTaskMemFree(source);
            return S_OK;
        }).Get(), &token);
    web->add_NavigationCompleted(Callback<ICoreWebView2NavigationCompletedEventHandler>(
        [](ICoreWebView2*, ICoreWebView2NavigationCompletedEventArgs* args) -> HRESULT {
            BOOL success = FALSE;
            if (SUCCEEDED(args->get_IsSuccess(&success)) && !success) fallback();
            return S_OK;
        }).Get(), &token);
    resize();
    return web->Navigate(entry);
}

void initialize(HWND wizard, const std::wstring& root) {
    session.wizard = wizard;
    session.webRoot = root;
    session.style = GetWindowLongPtrW(wizard, GWL_STYLE);
    GetWindowRect(wizard, &session.bounds);
    if (!SetWindowSubclass(wizard, wizardProc, timerId, 0)) { session.failed = true; return; }
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) { fallback(); return; }
    session.comInitialized = true;
    session.overlay = CreateWindowExW(0, L"STATIC", nullptr, WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                                     0, 0, 0, 0, wizard, nullptr, GetModuleHandleW(nullptr), nullptr);
    if (!session.overlay) { fallback(); return; }
    session.launchDeadline = GetTickCount64() + 15000;
    if (!SetTimer(wizard, timerId, 100, nullptr)) { fallback(); return; }
    const HRESULT status = CreateCoreWebView2EnvironmentWithOptions(nullptr,
        (root + L"\\..\\iris-web-profile").c_str(), nullptr,
        Callback<ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler>(
            [](HRESULT created, ICoreWebView2Environment* environment) -> HRESULT {
                if (!session.wizard || session.failed) return S_OK;
                if (FAILED(created) || !environment) { fallback(); return S_OK; }
                session.environment = environment;
                if (FAILED(environment->CreateCoreWebView2Controller(session.overlay,
                    Callback<ICoreWebView2CreateCoreWebView2ControllerCompletedHandler>(
                        [](HRESULT createdController, ICoreWebView2Controller* controller) -> HRESULT {
                            if (!session.wizard || session.failed) {
                                if (controller) controller->Close();
                                return S_OK;
                            }
                            if (FAILED(createdController) || FAILED(attachController(controller))) fallback();
                            return S_OK;
                        }).Get()))) fallback();
                return S_OK;
            }).Get());
    if (FAILED(status)) fallback();
}
}

extern "C" void __cdecl Attach(HWND window, int, wchar_t*, StackItem** stack, void*) {
    const auto root = pop(stack);
    const auto page = pop(stack);
    const auto path = pop(stack);
    const auto installedVersion = pop(stack);
    const auto requiredKiB = pop(stack);
    const auto option = pop(stack);
    if (!window) return;
    if (!session.wizard) initialize(window, root);
    if (session.failed) return;
    session.page = page;
    session.option = reinterpret_cast<HWND>(static_cast<UINT_PTR>(_wcstoui64(option.c_str(), nullptr, 10)));
    session.installDir = path;
    if (session.installedVersion.empty()) session.installedVersion = installedVersion.empty() ? currentVersion() : installedVersion;
    session.requiredBytes = _wcstoui64(requiredKiB.c_str(), nullptr, 10) * 1024;
    session.removing = page == L"uninstall" || page == L"uninstalling" || page == L"uncompleted";
    session.installing = page == L"installing" || page == L"uninstalling";
    session.advanced = false;
    session.completed = page == L"completed" || page == L"uncompleted";
    if (session.completed) outcome(true);
    PostMessageW(window, actionMessage, 0, 0);
}

extern "C" void __cdecl Shortcuts(HWND, int capacity, wchar_t*, StackItem** stack, void*) {
    const bool active = session.installRequested;
    push(stack, capacity, active ? (session.selectStart ? L"1" : L"0") : L"-1");
    push(stack, capacity, active ? (session.selectDesktop ? L"1" : L"0") : L"-1");
}

extern "C" void __cdecl Result(HWND, int, wchar_t*, StackItem** stack, void*) {
    const bool success = pop(stack) == L"success";
    if (!success) {
        session.installing = false;
        outcome(false);
    }
}

extern "C" void __cdecl Active(HWND, int capacity, wchar_t*, StackItem** stack, void*) {
    push(stack, capacity, session.ready ? L"1" : L"0");
}
