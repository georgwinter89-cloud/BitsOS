/* W63 WB: what host/tests/wn/05-stage.sh asks of the Windows folder's parts, built with mingw-w64 for both sides of
 * WoW64 (x86_64 and i686).
 *   parts-probe dll NAME...  loads each DLL as a program does and prints "dll NAME PATH" (the file Wine loaded) or
 *                            "dll NAME failed ERROR"
 *   parts-probe html         makes an HTML document through mshtml (Wine's Gecko), writes a paragraph into it and
 *                            reads the text back: prints "html TEXT" or "html failed HRESULT" (needs a desktop)
 *   parts-probe d3d11        makes a Direct3D 11 device on the first adapter (DXVK on Vulkan): prints "d3d11 device
 *                            LEVEL ADAPTER" or "d3d11 failed HRESULT" (needs a GPU)
 *   parts-probe d3d12        the same for Direct3D 12 (vkd3d-proton): "d3d12 device ADAPTER" or "d3d12 failed ..."
 * The Direct3D entry points are taken with GetProcAddress, as a game does, so the program links no import library
 * of them. */
#define COBJMACROS
#include <windows.h>
#include <mshtml.h>
#include <d3d11.h>
#include <dxgi.h>
#include <stdio.h>

/* mingw-w64's libuuid does not carry it. */
static const CLSID clsid_html_document = {0x25336920, 0x03f9, 0x11cf, {0x8f, 0xd0, 0x00, 0xaa, 0x00, 0x68, 0x6f, 0x13}};

static int dll(int n, char **names)
{
    int bad = 0;
    for (int i = 0; i < n; i++) {
        char path[MAX_PATH];
        HMODULE m = LoadLibraryA(names[i]);
        if (!m || !GetModuleFileNameA(m, path, sizeof path)) {
            printf("dll %s failed %lu\n", names[i], GetLastError());
            bad = 1;
            continue;
        }
        printf("dll %s %s\n", names[i], path);
    }
    return bad;
}

static int html(void)
{
    IHTMLDocument2 *doc;
    IHTMLElement *body;
    SAFEARRAY *sa;
    VARIANT *v;
    BSTR text;
    HRESULT hr = CoInitialize(NULL);
    if (FAILED(hr)) { printf("html failed CoInitialize %08lx\n", hr); return 1; }
    hr = CoCreateInstance(&clsid_html_document, NULL, CLSCTX_INPROC_SERVER, &IID_IHTMLDocument2, (void **)&doc);
    if (FAILED(hr)) { printf("html failed CoCreateInstance %08lx\n", hr); return 1; }
    sa = SafeArrayCreateVector(VT_VARIANT, 0, 1);
    SafeArrayAccessData(sa, (void **)&v);
    V_VT(v) = VT_BSTR;
    V_BSTR(v) = SysAllocString(L"<p>Gecko draws here</p>");
    SafeArrayUnaccessData(sa);
    hr = IHTMLDocument2_write(doc, sa);
    if (FAILED(hr)) { printf("html failed write %08lx\n", hr); return 1; }
    hr = IHTMLDocument2_get_body(doc, &body);
    if (FAILED(hr) || !body) { printf("html failed get_body %08lx\n", hr); return 1; }
    hr = IHTMLElement_get_innerText(body, &text);
    if (FAILED(hr) || !text) { printf("html failed get_innerText %08lx\n", hr); return 1; }
    printf("html %ls\n", text);
    return 0;
}

static void *entry(const char *dll, const char *name)
{
    HMODULE m = LoadLibraryA(dll);
    return m ? (void *)GetProcAddress(m, name) : NULL;
}

/* The first adapter's name, through DXGI (DXVK's dxgi.dll, which vkd3d-proton shares). */
static void adapter(char *out, size_t n)
{
    HRESULT (WINAPI *create)(REFIID, void **) = (void *)entry("dxgi.dll", "CreateDXGIFactory1");
    IDXGIFactory1 *f;
    IDXGIAdapter1 *a;
    DXGI_ADAPTER_DESC1 d;
    snprintf(out, n, "?");
    if (!create || FAILED(create(&IID_IDXGIFactory1, (void **)&f))) return;
    if (SUCCEEDED(IDXGIFactory1_EnumAdapters1(f, 0, &a)) && SUCCEEDED(IDXGIAdapter1_GetDesc1(a, &d)))
        snprintf(out, n, "%ls", d.Description);
}

static int d3d11(void)
{
    PFN_D3D11_CREATE_DEVICE create = entry("d3d11.dll", "D3D11CreateDevice");
    ID3D11Device *dev;
    D3D_FEATURE_LEVEL level;
    char name[1600];
    HRESULT hr;
    if (!create) { printf("d3d11 failed no D3D11CreateDevice %lu\n", GetLastError()); return 1; }
    hr = create(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, NULL, 0, D3D11_SDK_VERSION, &dev, &level, NULL);
    if (FAILED(hr)) { printf("d3d11 failed %08lx\n", hr); return 1; }
    adapter(name, sizeof name);
    printf("d3d11 device %x %s\n", (unsigned)level, name);
    return 0;
}

static int d3d12(void)
{
    /* IID_ID3D12Device, from d3d12.h (not every mingw-w64 carries the header). */
    static const GUID iid_device = {0x189819f1, 0x1db6, 0x4b57, {0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7}};
    HRESULT (WINAPI *create)(IUnknown *, D3D_FEATURE_LEVEL, REFIID, void **) = (void *)entry("d3d12.dll", "D3D12CreateDevice");
    IUnknown *dev;
    char name[1600];
    HRESULT hr;
    if (!create) { printf("d3d12 failed no D3D12CreateDevice %lu\n", GetLastError()); return 1; }
    hr = create(NULL, D3D_FEATURE_LEVEL_11_0, &iid_device, (void **)&dev);
    if (FAILED(hr)) { printf("d3d12 failed %08lx\n", hr); return 1; }
    adapter(name, sizeof name);
    printf("d3d12 device %s\n", name);
    return 0;
}

int main(int argc, char **argv)
{
    if (argc >= 3 && !strcmp(argv[1], "dll")) return dll(argc - 2, argv + 2);
    if (argc == 2 && !strcmp(argv[1], "html")) return html();
    if (argc == 2 && !strcmp(argv[1], "d3d11")) return d3d11();
    if (argc == 2 && !strcmp(argv[1], "d3d12")) return d3d12();
    printf("usage: parts-probe dll NAME... | html | d3d11 | d3d12\n");
    return 2;
}
