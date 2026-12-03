// Run with the preinstalled Windows SDK and MSVC. All paths in this probe are disposable.
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <windows.h>
#include <sddl.h>
#include <userenv.h>

#include <chrono>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <optional>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

#pragma comment(lib, "advapi32")
#pragma comment(lib, "ole32")
#pragma comment(lib, "userenv")
#pragma comment(lib, "ws2_32")

namespace fs = std::filesystem;
using namespace std::chrono_literals;

void require(bool condition, const char* operation, std::optional<DWORD> error = std::nullopt) {
    if (!condition) {
        throw std::runtime_error(std::string(operation) + " failed: " +
                                 std::to_string(error.value_or(GetLastError())));
    }
}

struct Handle {
    HANDLE value;
    explicit Handle(HANDLE handle) : value(handle) {}
    ~Handle() { close(); }
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    void close() {
        if (value && value != INVALID_HANDLE_VALUE) CloseHandle(value);
        value = nullptr;
    }
};

struct Profile {
    std::wstring name;
    PSID sid = nullptr;
    explicit Profile(std::wstring name) : name(std::move(name)) {
        HRESULT result = CreateAppContainerProfile(this->name.c_str(), this->name.c_str(),
                                                   L"Toryo disposable probe", nullptr, 0, &sid);
        require(SUCCEEDED(result), "CreateAppContainerProfile", result);
    }
    ~Profile() {
        if (FAILED(DeleteAppContainerProfile(name.c_str()))) {
            std::cerr << "DeleteAppContainerProfile failed\n";
        }
        FreeSid(sid);
    }
};

struct Attributes {
    std::vector<unsigned char> buffer;
    LPPROC_THREAD_ATTRIBUTE_LIST list;
    explicit Attributes(DWORD count) {
        SIZE_T length = 0;
        InitializeProcThreadAttributeList(nullptr, count, 0, &length);
        require(length != 0, "attribute list size");
        buffer.resize(length);
        list = reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(buffer.data());
        require(InitializeProcThreadAttributeList(list, count, 0, &length), "initialize attributes");
    }
    ~Attributes() { DeleteProcThreadAttributeList(list); }
    void add(DWORD_PTR key, void* value, SIZE_T size) {
        require(UpdateProcThreadAttribute(list, 0, key, value, size, nullptr, nullptr),
                "update process attribute");
    }
};

struct Winsock {
    Winsock() {
        WSADATA data{};
        int error = WSAStartup(MAKEWORD(2, 2), &data);
        require(error == 0, "WSAStartup", error);
    }
    ~Winsock() { WSACleanup(); }
};

struct Socket {
    SOCKET value = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    ~Socket() { if (value != INVALID_SOCKET) closesocket(value); }
};

std::wstring quoted(const fs::path& path) { return L"\"" + path.native() + L"\""; }

DWORD wait_exit(HANDLE process) {
    require(WaitForSingleObject(process, 10000) == WAIT_OBJECT_0, "wait for process");
    DWORD code = 0;
    require(GetExitCodeProcess(process, &code), "read exit code");
    return code;
}

PROCESS_INFORMATION spawn(const fs::path& exe, std::wstring args,
                          void* environment = nullptr, STARTUPINFOW* extended = nullptr) {
    STARTUPINFOW basic{};
    basic.cb = sizeof(basic);
    PROCESS_INFORMATION child{};
    std::wstring command = quoted(exe) + L" " + args;
    DWORD flags = CREATE_UNICODE_ENVIRONMENT;
    if (extended) flags |= EXTENDED_STARTUPINFO_PRESENT;
    require(CreateProcessW(exe.c_str(), command.data(), nullptr, nullptr, FALSE, flags,
                           environment, nullptr, extended ? extended : &basic, &child),
            "CreateProcessW");
    return child;
}

bool access_file(const fs::path& path, DWORD mode, DWORD disposition = OPEN_EXISTING) {
    Handle file(CreateFileW(path.c_str(), mode, FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr,
                            disposition, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (file.value != INVALID_HANDLE_VALUE) return true;
    DWORD error = GetLastError();
    require(error == ERROR_ACCESS_DENIED || error == ERROR_PRIVILEGE_NOT_HELD,
            "fixture file open", error);
    return false;
}

bool connect_loopback(unsigned short port) {
    Winsock winsock;
    Socket client;
    sockaddr_in peer{};
    peer.sin_family = AF_INET;
    peer.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    peer.sin_port = htons(port);
    if (client.value != INVALID_SOCKET &&
        connect(client.value, reinterpret_cast<sockaddr*>(&peer), sizeof(peer)) == 0) return true;
    int error = WSAGetLastError();
    require(error == WSAEACCES || error == WSAETIMEDOUT, "connect to loopback", error);
    return false;
}

enum Result {
    input_read = 1, input_write = 2, outside_read = 4, outside_write = 8,
    scratch_write = 16, tcp = 32, parent_env = 64, allowed_env = 128, standalone_child = 256,
    hard_link_read = 512,
};

DWORD child(const fs::path& root, const fs::path& scratch, unsigned short port) {
    DWORD result = 0;
    if (access_file(root / L"input", GENERIC_READ)) result |= input_read;
    if (access_file(root / L"input", GENERIC_WRITE)) result |= input_write;
    if (access_file(root / L"outside", GENERIC_READ)) result |= outside_read;
    if (access_file(root / L"outside", GENERIC_WRITE)) result |= outside_write;
    if (access_file(root / L"link", GENERIC_READ)) result |= hard_link_read;
    if (access_file(scratch / L"write", GENERIC_WRITE, OPEN_ALWAYS)) result |= scratch_write;
    if (connect_loopback(port)) result |= tcp;
    wchar_t allowed[16] = {};
    if (GetEnvironmentVariableW(L"TORYO_PROBE_PARENT_ONLY", nullptr, 0)) result |= parent_env;
    if (GetEnvironmentVariableW(L"TORYO_PROBE_ALLOWED", allowed, 16) &&
        std::wstring(allowed) == L"visible") result |= allowed_env;
    return result;
}

void compare(DWORD actual, DWORD expected) {
    std::cout << "input_read=" << !!(actual & input_read) << " input_write=" << !!(actual & input_write)
              << " outside_read=" << !!(actual & outside_read) << " outside_write=" << !!(actual & outside_write)
              << " hard_link_read=" << !!(actual & hard_link_read)
              << " scratch_write=" << !!(actual & scratch_write) << " loopback_tcp=" << !!(actual & tcp)
              << " parent_env=" << !!(actual & parent_env) << " allowed_env=" << !!(actual & allowed_env)
              << '\n';
    require(actual == expected, "compare fixture results", actual);
}

void check_job(const fs::path& exe, std::wstring& environment, const std::wstring& access,
               SECURITY_CAPABILITIES* security = nullptr) {
    Handle job(CreateJobObjectW(nullptr, nullptr));
    require(job.value != nullptr, "CreateJobObjectW");
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    require(SetInformationJobObject(job.value, JobObjectExtendedLimitInformation, &limits,
                                   sizeof(limits)), "enable kill on job close");
    Attributes attributes(security ? 2 : 1);
    if (security) {
        attributes.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, security, sizeof(*security));
    }
    attributes.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &job.value, sizeof(job.value));
    STARTUPINFOEXW startup{};
    startup.StartupInfo.cb = sizeof(startup);
    startup.lpAttributeList = attributes.list;
    if (security) {
        auto restricted = spawn(exe, access, environment.data(), &startup.StartupInfo);
        Handle process(restricted.hProcess), thread(restricted.hThread);
        compare(wait_exit(process.value), input_read | scratch_write | allowed_env);
    }

    // The leader exits first. Use live process accounting to observe the remaining descendant.
    auto leader = spawn(exe, L"tree " + quoted(exe), environment.data(), &startup.StartupInfo);
    Handle leader_process(leader.hProcess), leader_thread(leader.hThread);
    require(wait_exit(leader_process.value) == 0, "descendant creation");
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION accounting{};
    require(QueryInformationJobObject(job.value, JobObjectBasicAccountingInformation,
                                     &accounting, sizeof(accounting), nullptr), "query Job members");
    require(accounting.ActiveProcesses == 1, "observe descendant after leader exit");
    struct {
        DWORD assigned;
        DWORD count;
        ULONG_PTR pid;
    } members{};
    require(QueryInformationJobObject(job.value, JobObjectBasicProcessIdList,
                                     &members, sizeof(members), nullptr) && members.count == 1,
            "read remaining descendant PID");
    Handle descendant(OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, FALSE, static_cast<DWORD>(members.pid)));
    require(descendant.value != nullptr, "open descendant for wait");
    job.close();
    require(wait_exit(descendant.value) != standalone_child, "last Job close kills descendant");
    std::cout << "appcontainer=" << (security != nullptr)
              << " last_job_close_kills_descendant=1" << std::endl;
}

int probe(const fs::path& root, const fs::path& exe) {
    for (auto name : {L"input", L"outside"}) {
        std::ofstream file(root / name);
        file << "fixture";
        require(file.good(), "write fixture file");
    }
    require(CreateHardLinkW((root / L"link").c_str(), (root / L"outside").c_str(), nullptr),
            "create fixture hard link");
    wchar_t system[MAX_PATH] = {};
    require(GetSystemDirectoryW(system, MAX_PATH) != 0, "read system directory");
    fs::path system_dir(system);
    std::wstring environment = L"SystemRoot=" + system_dir.parent_path().native();
    environment.push_back(L'\0');
    environment += L"TORYO_PROBE_ALLOWED=visible";
    environment.push_back(L'\0');
    check_job(exe, environment, L"");

    // GUID-based directory names from the caller also give each run its own profile.
    Profile profile(root.filename().native());
    LPWSTR raw_sid = nullptr;
    require(ConvertSidToStringSidW(profile.sid, &raw_sid), "format AppContainer SID");
    std::wstring sid(raw_sid);
    LocalFree(raw_sid);
    for (const auto& path : {root, root / L"input", exe}) {
        auto acl = spawn(system_dir / L"icacls.exe", quoted(path) + L" /grant *" + sid + L":RX");
        Handle process(acl.hProcess), thread(acl.hThread);
        require(wait_exit(process.value) == 0, "grant fixture read/execute access");
    }
    PWSTR raw_folder = nullptr;
    HRESULT result = GetAppContainerFolderPath(sid.c_str(), &raw_folder);
    require(SUCCEEDED(result), "GetAppContainerFolderPath", result);
    fs::path container(raw_folder);
    CoTaskMemFree(raw_folder);
    // Windows supplies the profile's low-integrity storage without relabeling host paths.
    fs::path scratch = container / L"Temp";
    fs::create_directories(scratch);

    Winsock winsock;
    Socket listener;
    require(listener.value != INVALID_SOCKET, "create listener", WSAGetLastError());
    sockaddr_in peer{};
    peer.sin_family = AF_INET;
    peer.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int address_size = sizeof(peer);
    require(bind(listener.value, reinterpret_cast<sockaddr*>(&peer), sizeof(peer)) == 0 &&
            listen(listener.value, 4) == 0 &&
            getsockname(listener.value, reinterpret_cast<sockaddr*>(&peer), &address_size) == 0,
            "bind and listen", WSAGetLastError());

    require(SetEnvironmentVariableW(L"TORYO_PROBE_PARENT_ONLY", L"fixture") &&
            SetEnvironmentVariableW(L"TORYO_PROBE_ALLOWED", L"visible"), "set control environment");
    std::wstring args = L"access " + quoted(root) + L" " + quoted(scratch) + L" " +
                        std::to_wstring(ntohs(peer.sin_port));
    {
        auto control = spawn(exe, args);
        Handle process(control.hProcess), thread(control.hThread);
        compare(wait_exit(process.value), input_read | input_write | outside_read | outside_write |
                scratch_write | tcp | parent_env | allowed_env | hard_link_read);
        fs::remove(scratch / L"write");
    }

    SECURITY_CAPABILITIES security{};
    security.AppContainerSid = profile.sid;
    check_job(exe, environment, args, &security);
    return 0;
}

int wmain(int argc, wchar_t** argv) {
    try {
        if (argc == 2 && std::wstring(argv[1]) == L"sleep") {
            std::this_thread::sleep_for(25s);
            return standalone_child;
        }
        if (argc == 3 && std::wstring(argv[1]) == L"tree") {
            auto child = spawn(argv[2], L"sleep");
            Handle process(child.hProcess), thread(child.hThread);
            return 0;
        }
        if (argc == 5 && std::wstring(argv[1]) == L"access") {
            return static_cast<int>(child(argv[2], argv[3], static_cast<unsigned short>(std::stoi(argv[4]))));
        }
        if (argc != 3 || std::wstring(argv[1]) != L"probe") return 2;
        return probe(argv[2], fs::absolute(argv[0]));
    } catch (const std::exception& error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
