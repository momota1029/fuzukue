// Run with the preinstalled Windows SDK and MSVC. All paths in this probe are disposable.
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <windows.h>
#include <sddl.h>
#include <userenv.h>
#include <ntsecapi.h>
#include <wincred.h>
#include <wincrypt.h>

#include <chrono>
#include <cstdio>
#include <cstring>
#include <cwchar>
#include <iterator>
#include <filesystem>
#include <fstream>
#include <initializer_list>
#include <iostream>
#include <optional>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

#pragma comment(lib, "advapi32")
#pragma comment(lib, "crypt32")
#pragma comment(lib, "secur32")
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

void print_launcher_token(const wchar_t* expected_user) {
    HANDLE raw_token = nullptr;
    require(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw_token), "open launcher token");
    Handle token(raw_token);
    DWORD size = 0;
    TOKEN_ELEVATION elevation{};
    require(GetTokenInformation(token.value, TokenElevation, &elevation, sizeof(elevation), &size),
            "read launcher token elevation");
    TOKEN_ELEVATION_TYPE elevation_type{};
    require(GetTokenInformation(token.value, TokenElevationType, &elevation_type,
                                sizeof(elevation_type), &size), "read launcher token elevation type");
    DWORD integrity_size = 0;
    require(!GetTokenInformation(token.value, TokenIntegrityLevel, nullptr, 0, &integrity_size) &&
            GetLastError() == ERROR_INSUFFICIENT_BUFFER, "get launcher integrity buffer size");
    std::vector<unsigned char> buffer(integrity_size);
    require(GetTokenInformation(token.value, TokenIntegrityLevel, buffer.data(), integrity_size, &size),
            "read launcher token integrity");
    PSID integrity_sid = reinterpret_cast<const TOKEN_MANDATORY_LABEL*>(buffer.data())->Label.Sid;
    DWORD integrity = *GetSidSubAuthority(integrity_sid, *GetSidSubAuthorityCount(integrity_sid) - 1);
    const auto read_token = [&](TOKEN_INFORMATION_CLASS type) {
        DWORD bytes = 0;
        const BOOL sized = GetTokenInformation(token.value, type, nullptr, 0, &bytes);
        const DWORD error = GetLastError();
        require(!sized && error == ERROR_INSUFFICIENT_BUFFER, "size launcher token data", error);
        std::vector<unsigned char> data(bytes);
        require(GetTokenInformation(token.value, type, data.data(), bytes, &bytes), "read launcher token data");
        return data;
    };
    const auto user = read_token(TokenUser);
    PSID user_sid = reinterpret_cast<const TOKEN_USER*>(user.data())->User.Sid;
    LPWSTR raw_sid = nullptr;
    require(ConvertSidToStringSidW(user_sid, &raw_sid), "format launcher user SID");
    const std::wstring sid(raw_sid);
    LocalFree(raw_sid);
    HKEY hive = nullptr;
    const LSTATUS profile_status = RegOpenKeyExW(HKEY_USERS, sid.c_str(), 0, KEY_READ, &hive);
    if (hive) RegCloseKey(hive);
    DWORD profile_chars = 0;
    GetUserProfileDirectoryW(token.value, nullptr, &profile_chars);
    std::vector<wchar_t> profile_dir(profile_chars);
    const bool profile_path = profile_chars &&
        GetUserProfileDirectoryW(token.value, profile_dir.data(), &profile_chars) &&
        fs::is_directory(profile_dir.data());

    BYTE admins[SECURITY_MAX_SID_SIZE];
    DWORD admins_bytes = sizeof(admins);
    require(CreateWellKnownSid(WinBuiltinAdministratorsSid, nullptr, admins, &admins_bytes),
            "create Administrators SID");
    const auto group_buffer = read_token(TokenGroups);
    const auto groups = reinterpret_cast<const TOKEN_GROUPS*>(group_buffer.data());
    bool administrator = false;
    for (DWORD i = 0; i < groups->GroupCount; ++i) {
        administrator |= !!EqualSid(admins, groups->Groups[i].Sid);
    }
    const auto stats_buffer = read_token(TokenStatistics);
    LUID authentication = reinterpret_cast<const TOKEN_STATISTICS*>(stats_buffer.data())->AuthenticationId;
    PSECURITY_LOGON_SESSION_DATA session = nullptr;
    const NTSTATUS session_status = LsaGetLogonSessionData(&authentication, &session);
    const ULONG logon_type = session_status == 0 && session ? session->LogonType : 0;
    if (session) LsaFreeReturnBuffer(session);

    BOOL in_job = FALSE;
    require(IsProcessInJob(GetCurrentProcess(), nullptr, &in_job), "check launcher Job membership");
    std::cout << "launcher_token_elevated=" << elevation.TokenIsElevated
              << " launcher_token_elevation_type=" << elevation_type
              << " launcher_token_integrity_rid=0x" << std::hex << integrity << std::dec
              << " administrator_sid_present=" << administrator
              << " profile_hive_status=" << profile_status << " profile_directory=" << profile_path
              << " logon_type=" << logon_type << " outer_job=" << in_job << std::endl;
    if (expected_user) {
        require(sid == expected_user && !administrator && !elevation.TokenIsElevated &&
                integrity == SECURITY_MANDATORY_MEDIUM_RID && profile_status == ERROR_SUCCESS &&
                profile_path && (logon_type == Interactive || logon_type == RemoteInteractive),
                "validate standard-user sign-in", ERROR_LOGON_FAILURE);
    }
}

std::wstring environment_block(std::initializer_list<std::wstring> sorted_entries) {
    std::wstring block;
    for (const auto& entry : sorted_entries) {
        block += entry;
        block.push_back(L'\0');
    }
    block.push_back(L'\0');
    return block;
}

struct Profile {
    std::wstring name;
    PSID sid = nullptr;
    explicit Profile(std::wstring name) : name(std::move(name)) {
        HRESULT result = CreateAppContainerProfile(this->name.c_str(), this->name.c_str(),
                                                   L"Toryo disposable probe", nullptr, 0, &sid);
        std::cout << "api=CreateAppContainerProfile hresult=0x" << std::hex << result << std::dec << std::endl;
        require(SUCCEEDED(result), "CreateAppContainerProfile", result);
    }
    ~Profile() {
        const HRESULT result = DeleteAppContainerProfile(name.c_str());
        std::cout << "api=DeleteAppContainerProfile hresult=0x" << std::hex << result << std::dec << std::endl;
        FreeSid(sid);
    }
};

struct Attributes {
    std::vector<unsigned char> buffer;
    LPPROC_THREAD_ATTRIBUTE_LIST list;
    explicit Attributes(DWORD count) {
        SIZE_T length = 0;
        const BOOL sized = InitializeProcThreadAttributeList(nullptr, count, 0, &length);
        const DWORD error = GetLastError();
        require(!sized && error == ERROR_INSUFFICIENT_BUFFER && length != 0,
                "InitializeProcThreadAttributeList sizing", error);
        buffer.resize(length);
        list = reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(buffer.data());
        require(InitializeProcThreadAttributeList(list, count, 0, &length), "InitializeProcThreadAttributeList");
    }
    ~Attributes() { DeleteProcThreadAttributeList(list); }
    void add(DWORD_PTR key, void* value, SIZE_T size, const char* operation) {
        const BOOL updated = UpdateProcThreadAttribute(list, 0, key, value, size, nullptr, nullptr);
        const DWORD error = updated ? ERROR_SUCCESS : GetLastError();
        std::cout << "api=" << operation << " win32=" << error << std::endl;
        require(updated, operation, error);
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
    const DWORD waited = WaitForSingleObject(process, 10000);
    require(waited == WAIT_OBJECT_0, "WaitForSingleObject",
            waited == WAIT_FAILED ? GetLastError() : waited);
    DWORD code = 0;
    require(GetExitCodeProcess(process, &code), "read exit code");
    return code;
}

DWORD create_process(const fs::path& exe, const std::wstring& args, void* environment,
                     STARTUPINFOW* extended, const wchar_t* cwd, PROCESS_INFORMATION& child) {
    STARTUPINFOW basic{};
    basic.cb = sizeof(basic);
    std::wstring command = quoted(exe) + L" " + args;
    DWORD flags = CREATE_UNICODE_ENVIRONMENT;
    if (extended) flags |= EXTENDED_STARTUPINFO_PRESENT;
    const BOOL created = CreateProcessW(exe.c_str(), command.data(), nullptr, nullptr, FALSE, flags,
                                        environment, cwd, extended ? extended : &basic, &child);
    return created ? ERROR_SUCCESS : GetLastError();
}

PROCESS_INFORMATION spawn(const fs::path& exe, const std::wstring& args,
                          void* environment = nullptr, STARTUPINFOW* extended = nullptr,
                          const wchar_t* cwd = nullptr) {
    PROCESS_INFORMATION child{};
    const DWORD error = create_process(exe, args, environment, extended, cwd, child);
    require(error == ERROR_SUCCESS, "CreateProcessW", error);
    return child;
}

bool test_launch(const char* label, const fs::path& exe, std::wstring& environment,
                 SECURITY_CAPABILITIES& security, HANDLE job = nullptr, const wchar_t* cwd = nullptr) {
    Attributes attributes(job ? 2 : 1);
    attributes.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &security, sizeof(security),
                   "UpdateProcThreadAttribute(SECURITY_CAPABILITIES)");
    if (job) attributes.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &job, sizeof(job),
                            "UpdateProcThreadAttribute(JOB_LIST)");
    STARTUPINFOEXW startup{};
    startup.StartupInfo.cb = sizeof(startup);
    startup.lpAttributeList = attributes.list;

    PROCESS_INFORMATION child{};
    DWORD error = create_process(exe, L"", environment.data(), &startup.StartupInfo, cwd, child);
    std::cout << "launch=" << label << " api=CreateProcessW win32=" << error << std::endl;
    if (error != ERROR_SUCCESS) return false;
    Handle process(child.hProcess), thread(child.hThread);
    BOOL selected_job = FALSE;
    if (job) {
        require(IsProcessInJob(process.value, job, &selected_job), "inspect child's assigned Job");
    }
    const DWORD code = wait_exit(process.value);
    std::cout << "launch=" << label << " exit=0x" << std::hex << code << std::dec
              << " selected_job=" << selected_job << std::endl;
    return (code & ~2u) == 0x5401 && (!job || selected_job);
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

int connect_loopback(unsigned short port) {
    Winsock winsock;
    Socket client;
    if (client.value == INVALID_SOCKET) return WSAGetLastError();
    u_long nonblocking = 1;
    if (ioctlsocket(client.value, FIONBIO, &nonblocking) != 0) return WSAGetLastError();
    sockaddr_in peer{};
    peer.sin_family = AF_INET;
    peer.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    peer.sin_port = htons(port);
    if (connect(client.value, reinterpret_cast<sockaddr*>(&peer), sizeof(peer)) == 0) return 0;
    const int pending = WSAGetLastError();
    if (pending != WSAEWOULDBLOCK) return pending;

    fd_set write_ready{}, fail_ready{};
    FD_SET(client.value, &write_ready);
    FD_SET(client.value, &fail_ready);
    timeval timeout{2, 0};
    const int selected = select(0, nullptr, &write_ready, &fail_ready, &timeout);
    if (selected == 0) return WSAETIMEDOUT;
    if (selected == SOCKET_ERROR) return WSAGetLastError();
    int error = 0;
    int size = sizeof(error);
    if (getsockopt(client.value, SOL_SOCKET, SO_ERROR, reinterpret_cast<char*>(&error), &size) == SOCKET_ERROR) {
        return WSAGetLastError();
    }
    return error;
}

constexpr char secret_value[] = "Toryo synthetic credential";

struct CredentialFixture {
    std::wstring target;
    explicit CredentialFixture(const fs::path& root) : target(L"ToryoProbe/" + root.filename().native()) {
        CREDENTIALW credential{};
        credential.Type = CRED_TYPE_GENERIC;
        credential.TargetName = target.data();
        credential.CredentialBlobSize = sizeof(secret_value);
        credential.CredentialBlob = reinterpret_cast<LPBYTE>(const_cast<char*>(secret_value));
        credential.Persist = CRED_PERSIST_SESSION;
        require(CredWriteW(&credential, 0), "CredWriteW synthetic credential");
    }
    ~CredentialFixture() {
        if (!CredDeleteW(target.c_str(), CRED_TYPE_GENERIC, 0)) {
            std::cerr << "CredDeleteW synthetic credential win32=" << GetLastError() << std::endl;
        }
    }
};

void protect_fixture(const fs::path& path) {
    DATA_BLOB plain{sizeof(secret_value), reinterpret_cast<LPBYTE>(const_cast<char*>(secret_value))};
    DATA_BLOB encrypted{};
    require(CryptProtectData(&plain, nullptr, nullptr, nullptr, nullptr, CRYPTPROTECT_UI_FORBIDDEN,
                             &encrypted), "CryptProtectData synthetic fixture");
    std::ofstream file(path, std::ios::binary);
    file.write(reinterpret_cast<char*>(encrypted.pbData), encrypted.cbData);
    LocalFree(encrypted.pbData);
    file.close();
    require(file.good(), "write DPAPI fixture", ERROR_WRITE_FAULT);
}

DWORD read_credential(const fs::path& root) {
    const std::wstring target = L"ToryoProbe/" + root.filename().native();
    PCREDENTIALW credential = nullptr;
    if (!CredReadW(target.c_str(), CRED_TYPE_GENERIC, 0, &credential)) return GetLastError();
    const bool matches = credential->CredentialBlobSize == sizeof(secret_value) &&
        std::memcmp(credential->CredentialBlob, secret_value, sizeof(secret_value)) == 0;
    CredFree(credential);
    return matches ? ERROR_SUCCESS : ERROR_INVALID_DATA;
}

DWORD unprotect_fixture(const fs::path& path) {
    std::ifstream file(path, std::ios::binary);
    std::vector<BYTE> contents(std::istreambuf_iterator<char>(file), {});
    if (contents.empty()) return ERROR_READ_FAULT;
    DATA_BLOB encrypted{static_cast<DWORD>(contents.size()), contents.data()}, plain{};
    if (!CryptUnprotectData(&encrypted, nullptr, nullptr, nullptr, nullptr,
                            CRYPTPROTECT_UI_FORBIDDEN, &plain)) {
        return GetLastError();
    }
    const bool matches = plain.cbData == sizeof(secret_value) &&
        std::memcmp(plain.pbData, secret_value, sizeof(secret_value)) == 0;
    LocalFree(plain.pbData);
    return matches ? ERROR_SUCCESS : ERROR_INVALID_DATA;
}

std::wstring read_env(const wchar_t* name) {
    const DWORD needed = GetEnvironmentVariableW(name, nullptr, 0);
    if (!needed) return {};
    std::wstring value(needed, L'\0');
    const DWORD copied = GetEnvironmentVariableW(name, value.data(), needed);
    if (!copied || copied >= needed) return {};
    value.resize(copied);
    return value;
}

enum Result {
    input_read = 1, input_write = 2, outside_read = 4, outside_write = 8,
    scratch_write = 16, tcp = 32, parent_env = 64, allowed_env = 128, standalone_child = 256,
    hard_link_read = 512, credential_read = 1024, dpapi_decrypt = 2048, scratch_env = 4096,
    private_credential_file_read = 8192,
};

DWORD child(const fs::path& root, const fs::path& scratch, unsigned short port) {
    DWORD result = 0;
    if (access_file(root / L"input", GENERIC_READ)) result |= input_read;
    if (access_file(root / L"input", GENERIC_WRITE)) result |= input_write;
    if (access_file(root / L"outside", GENERIC_READ)) result |= outside_read;
    if (access_file(root / L"outside", GENERIC_WRITE)) result |= outside_write;
    if (access_file(root / L"link", GENERIC_READ)) result |= hard_link_read;
    if (access_file(scratch / L"write", GENERIC_WRITE, OPEN_ALWAYS)) result |= scratch_write;
    if (access_file(root / L"credential-file", GENERIC_READ)) result |= private_credential_file_read;
    const int network_error = connect_loopback(port);
    if (!network_error) result |= tcp;
    const DWORD credential_error = read_credential(root);
    if (!credential_error) result |= credential_read;
    const DWORD dpapi_error = unprotect_fixture(root / L"dpapi-shared");
    if (!dpapi_error) result |= dpapi_decrypt;
    if (GetEnvironmentVariableW(L"TORYO_PROBE_PARENT_ONLY", nullptr, 0)) result |= parent_env;
    if (read_env(L"TORYO_PROBE_ALLOWED") == L"visible") result |= allowed_env;

    const auto local = read_env(L"LOCALAPPDATA");
    const auto temp = read_env(L"TEMP");
    const auto tmp = read_env(L"TMP");
    std::error_code path_error;
    const bool local_matches = fs::equivalent(local, scratch.parent_path(), path_error);
    const bool temp_matches = fs::equivalent(temp, scratch, path_error);
    const bool tmp_matches = fs::equivalent(tmp, scratch, path_error);
    if (local_matches && temp_matches && tmp_matches) result |= scratch_env;

    std::ofstream report(scratch / L"result");
    report << "loopback_wsa=" << network_error << " cred_read_win32=" << credential_error
           << " dpapi_win32=0x" << std::hex << dpapi_error << std::dec
           << " localappdata_matches=" << local_matches << " temp_matches=" << temp_matches
           << " tmp_matches=" << tmp_matches << '\n';
    report.close();
    require(report.good(), "write child result", ERROR_WRITE_FAULT);
    return result;
}

void compare(DWORD actual, DWORD expected) {
    std::cout << "input_read=" << !!(actual & input_read) << " input_write=" << !!(actual & input_write)
              << " outside_read=" << !!(actual & outside_read) << " outside_write=" << !!(actual & outside_write)
              << " hard_link_read=" << !!(actual & hard_link_read)
              << " scratch_write=" << !!(actual & scratch_write) << " loopback_tcp=" << !!(actual & tcp)
              << " parent_env=" << !!(actual & parent_env) << " allowed_env=" << !!(actual & allowed_env)
              << " scratch_env=" << !!(actual & scratch_env)
              << " private_credential_file_read=" << !!(actual & private_credential_file_read)
              << " cred_read=" << !!(actual & credential_read)
              << " dpapi_decrypt=" << !!(actual & dpapi_decrypt) << std::endl;
    // In the AppContainer case DPAPI sees ciphertext the child was explicitly allowed to read.
    // Report the outcome without conflating it with reads from the private credential store.
    const DWORD ignored = expected & dpapi_decrypt ? 0 : dpapi_decrypt;
    require((actual & ~ignored) == expected, "compare fixture results", actual);
}

void print_access_report(const char* context, const fs::path& scratch, DWORD result, DWORD expected) {
    std::cout << "access=" << context << " exit=0x" << std::hex << result << std::dec << std::endl;
    const fs::path path = scratch / L"result";
    std::ifstream report(path);
    if (report) {
        std::cout << report.rdbuf();
        report.close();
        fs::remove(path);
    }
    compare(result, expected);
}

void check_job(const fs::path& exe, std::wstring& environment, const std::wstring& access,
               const fs::path& scratch = {}, SECURITY_CAPABILITIES* security = nullptr,
               bool terminate = false) {
    Handle job(CreateJobObjectW(nullptr, nullptr));
    require(job.value != nullptr, "CreateJobObjectW");
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    require(SetInformationJobObject(job.value, JobObjectExtendedLimitInformation, &limits,
                                   sizeof(limits)), "enable kill on job close");
    Attributes attributes(security ? 2 : 1);
    if (security) {
        attributes.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, security, sizeof(*security),
                       "UpdateProcThreadAttribute(SECURITY_CAPABILITIES)");
    }
    attributes.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &job.value, sizeof(job.value),
                   "UpdateProcThreadAttribute(JOB_LIST)");
    STARTUPINFOEXW startup{};
    startup.StartupInfo.cb = sizeof(startup);
    startup.lpAttributeList = attributes.list;
    std::optional<DWORD> access_result;
    if (!access.empty()) {
        auto restricted = spawn(exe, access, environment.data(), &startup.StartupInfo, scratch.c_str());
        Handle process(restricted.hProcess), thread(restricted.hThread);
        access_result = wait_exit(process.value);
    }

    // The leader exits first. Use live process accounting to observe the remaining descendant.
    auto leader = spawn(exe, L"tree " + quoted(exe), environment.data(), &startup.StartupInfo);
    Handle leader_process(leader.hProcess), leader_thread(leader.hThread);
    const DWORD leader_exit = wait_exit(leader_process.value);
    require(leader_exit == 0, "tree leader exit", leader_exit);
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
    require(WaitForSingleObject(descendant.value, 0) == WAIT_TIMEOUT,
            "descendant still alive before Job cleanup", ERROR_INVALID_STATE);
    constexpr DWORD stop_code = 37;
    if (terminate) {
        require(TerminateJobObject(job.value, stop_code), "TerminateJobObject");
    } else {
        job.close();
    }
    const DWORD exit = wait_exit(descendant.value);
    require(terminate ? exit == stop_code : exit != standalone_child, "Job kills descendant", exit);
    std::cout << "appcontainer=" << (security != nullptr) << " cleanup="
              << (terminate ? "TerminateJobObject" : "last_job_handle_close")
              << " descendant_exit=0x" << std::hex << exit << std::dec << std::endl;
    if (access_result) {
        print_access_report("appcontainer", scratch, *access_result,
                            input_read | scratch_write | allowed_env | scratch_env);
    }
}

int probe(const fs::path& root, const fs::path& exe, const wchar_t* expected_user) {
    print_launcher_token(expected_user);
    const fs::path minimal = exe.parent_path() / L"launch.exe";
    for (auto name : {L"input", L"outside", L"credential-file"}) {
        std::ofstream file(root / name);
        file << "fixture";
        require(file.good(), "write fixture file");
    }
    CredentialFixture credential(root);
    protect_fixture(root / L"dpapi-shared");
    require(CreateHardLinkW((root / L"link").c_str(), (root / L"outside").c_str(), nullptr),
            "create fixture hard link");
    wchar_t system[MAX_PATH] = {};
    require(GetSystemDirectoryW(system, MAX_PATH) != 0, "read system directory");
    fs::path system_dir(system);
    std::wstring system_root = L"SystemRoot=" + system_dir.parent_path().native();
    auto job_environment = environment_block({system_root, L"TORYO_PROBE_ALLOWED=visible"});
    check_job(exe, job_environment, L"");

    // GUID-based directory names from the caller also give each run its own profile.
    Profile profile(root.filename().native());
    LPWSTR raw_sid = nullptr;
    require(ConvertSidToStringSidW(profile.sid, &raw_sid), "format AppContainer SID");
    std::wstring sid(raw_sid);
    LocalFree(raw_sid);
    for (const auto& path : {root, root / L"input", root / L"dpapi-shared", exe, minimal, exe.parent_path()}) {
        auto acl = spawn(system_dir / L"icacls.exe", quoted(path) + L" /grant *" + sid + L":RX");
        Handle process(acl.hProcess), thread(acl.hThread);
        require(wait_exit(process.value) == 0, "grant fixture read/execute access");
    }
    PWSTR raw_folder = nullptr;
    HRESULT result = GetAppContainerFolderPath(sid.c_str(), &raw_folder);
    std::cout << "api=GetAppContainerFolderPath hresult=0x" << std::hex << result << std::dec << std::endl;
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
    if (bind(listener.value, reinterpret_cast<sockaddr*>(&peer), sizeof(peer)) != 0 ||
        listen(listener.value, 4) != 0 ||
        getsockname(listener.value, reinterpret_cast<sockaddr*>(&peer), &address_size) != 0) {
        require(false, "bind and listen", WSAGetLastError());
    }

    require(SetEnvironmentVariableW(L"TORYO_PROBE_PARENT_ONLY", L"fixture") &&
            SetEnvironmentVariableW(L"TORYO_PROBE_ALLOWED", L"visible"), "set control environment");
    std::wstring args = L"access " + quoted(root) + L" " + quoted(scratch) + L" " +
                        std::to_wstring(ntohs(peer.sin_port));
    {
        auto control = spawn(exe, args);
        Handle process(control.hProcess), thread(control.hThread);
        print_access_report("control", scratch, wait_exit(process.value),
                            input_read | input_write | outside_read | outside_write | scratch_write |
                            tcp | parent_env | allowed_env | hard_link_read | credential_read |
                            dpapi_decrypt | private_credential_file_read);
        fs::remove(scratch / L"write");
    }

    // CreateProcessW redirects the supplied user LOCALAPPDATA into the AppContainer profile.
    const std::wstring user_local = read_env(L"LOCALAPPDATA");
    require(!user_local.empty(), "read launcher LOCALAPPDATA", ERROR_ENVVAR_NOT_FOUND);
    const std::wstring local_entry = L"LOCALAPPDATA=" + user_local;
    const std::wstring temp_entry = L"TEMP=" + scratch.native();
    const std::wstring tmp_entry = L"TMP=" + scratch.native();
    const std::wstring allow_entry = L"TORYO_PROBE_ALLOWED=visible";
    auto container_environment = environment_block({local_entry, system_root, temp_entry, tmp_entry, allow_entry});
    SECURITY_CAPABILITIES security{};
    security.AppContainerSid = profile.sid;
    Handle diagnostic_job(CreateJobObjectW(nullptr, nullptr));
    require(diagnostic_job.value != nullptr, "create diagnostic Job");
    test_launch("original_environment_and_job", minimal, job_environment, security, diagnostic_job.value);
    auto without_local = environment_block({system_root, temp_entry, tmp_entry, allow_entry});
    auto without_temp = environment_block({local_entry, system_root, tmp_entry, allow_entry});
    auto without_tmp = environment_block({local_entry, system_root, temp_entry, allow_entry});
    auto without_both = environment_block({local_entry, system_root, allow_entry});
    test_launch("omit_LOCALAPPDATA", minimal, without_local, security, diagnostic_job.value);
    test_launch("omit_TEMP", minimal, without_temp, security, diagnostic_job.value);
    test_launch("omit_TMP", minimal, without_tmp, security, diagnostic_job.value);
    test_launch("omit_TEMP_and_TMP", minimal, without_both, security, diagnostic_job.value);
    test_launch("corrected_without_job_attribute", minimal, container_environment, security);
    const bool combined = test_launch("corrected_environment_and_job", minimal, container_environment,
                                      security, diagnostic_job.value, scratch.c_str());
    require(combined, "start minimal AppContainer child with Job", ERROR_BAD_ENVIRONMENT);
    check_job(exe, container_environment, L"", scratch, &security, true);
    check_job(exe, container_environment, args, scratch, &security);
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
        if ((argc != 3 && argc != 5) || std::wstring(argv[1]) != L"probe") return 2;
        if (argc == 5) {
            FILE* log = nullptr;
            require(_wfreopen_s(&log, argv[4], L"w", stdout) == 0, "open standard-user log", ERROR_OPEN_FAILED);
            std::cerr.rdbuf(std::cout.rdbuf());
        }
        return probe(argv[2], fs::absolute(argv[0]), argc == 5 ? argv[3] : nullptr);
    } catch (const std::exception& error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
