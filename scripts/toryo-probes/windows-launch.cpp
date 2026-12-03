// A CRT-free x64 child. Its exit code proves that the entry point actually ran.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

extern "C" void WINAPI probe_entry() {
    HANDLE token = nullptr;
    DWORD appcontainer = 0;
    DWORD bytes = 0;
    BOOL in_job = FALSE;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) ExitProcess(1);
    if (!GetTokenInformation(token, TokenIsAppContainer, &appcontainer, sizeof(appcontainer), &bytes)) {
        ExitProcess(2);
    }
    CloseHandle(token);
    if (!IsProcessInJob(GetCurrentProcess(), nullptr, &in_job)) ExitProcess(3);
    ExitProcess(0x5400 | (appcontainer ? 1 : 0) | (in_job ? 2 : 0));
}
