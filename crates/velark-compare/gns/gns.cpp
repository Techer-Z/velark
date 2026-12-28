// Valve's GameNetworkingSockets with the messages, programs and logs of `src/bin/lines`.
// Not part of the Rust build. `tests/gns.sh` fetches the library and compiles this.
//
//   gns server|client TRANSPORT PROGRAM SECONDS DIRECTORY
//
// TRANSPORT is `gns` with the library's defaults, `gns-told` with the send rate of LINES_RATE
// (bytes per second), or `gns-reliable`, which also repairs positions and voice.
#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

#include <unistd.h>

#include <steam/isteamnetworkingutils.h>
#include <steam/steamnetworkingsockets.h>

using namespace std::chrono;
using Clock = steady_clock;
using Bytes = std::vector<uint8_t>;

enum Kind : uint8_t { Position = 1, Voice = 2, Event = 3, File = 4 };
struct Shape {
  Kind kind;
  nanoseconds every;
  size_t size;
};
const Shape SHAPES[] = {{Position, nanoseconds(1000000000 / 60), 64},
                        {Voice, milliseconds(20), 120},
                        {Event, milliseconds(50), 40}};
const size_t CHUNK = 16 * 1024;
const int BUFFER = 8 << 20;
// The library has no call that waits for a message.
const auto NAP = microseconds(250);

[[noreturn]] void fail(const std::string &why) {
  fprintf(stderr, "gns: %s\n", why.c_str());
  exit(1);
}
uint64_t now_ns() {
  return duration_cast<nanoseconds>(system_clock::now().time_since_epoch()).count();
}
Bytes message(Kind kind, size_t size, uint32_t number, uint64_t due) {
  Bytes m(size, kind);
  for (int i = 0; i < 4; i++) m[1 + i] = uint8_t(number >> (24 - 8 * i));
  for (int i = 0; i < 8; i++) m[5 + i] = uint8_t(due >> (56 - 8 * i));
  return m;
}
uint64_t number_at(const uint8_t *p, int bytes) {
  uint64_t n = 0;
  for (int i = 0; i < bytes; i++) n = n << 8 | p[i];
  return n;
}

// Ticks of 10 ms: this process, and everything the machine did.
std::pair<uint64_t, uint64_t> cpu() {
  std::ifstream self("/proc/self/stat"), all("/proc/stat");
  std::string text, word;
  std::getline(self, text);
  std::istringstream rest(text.substr(text.rfind(')') + 2));
  uint64_t own = 0, busy = 0, n;
  for (int i = 0; rest >> word; i++)
    if (i == 11 || i == 12) own += std::stoull(word);
  all >> word;
  for (int i = 0; i < 8 && all >> n; i++)
    if (i != 3 && i != 4 && i != 7) busy += n;
  return {own, busy};
}

ISteamNetworkingSockets *net() { return SteamNetworkingSockets(); }

EResult send(HSteamNetConnection to, const Bytes &m, int flags) {
  auto *out = SteamNetworkingUtils()->AllocateMessage(int(m.size()));
  memcpy(out->m_pData, m.data(), m.size());
  out->m_conn = to;
  out->m_nFlags = flags;
  out->m_idxLane = uint16_t(m[0] - 1);
  int64 result = 0;
  net()->SendMessages(1, &out, &result, true);
  return result < 0 ? EResult(-result) : k_EResultOK;
}
// Positions first, then voice and button presses, then the file.
void lanes(HSteamNetConnection c) {
  const int priorities[] = {0, 1, 1, 3};
  const uint16 weights[] = {1, 1, 1, 1};
  if (net()->ConfigureConnectionLanes(c, 4, priorities, weights) != k_EResultOK) fail("lanes");
}

struct Server {
  HSteamNetPollGroup group;
} server;
struct Client {
  // What each connection sends once it is up. Empty for the one that carries a program.
  std::map<HSteamNetConnection, Bytes> first;
  bool up = false, ended = false;
} client;

void server_changed(SteamNetConnectionStatusChangedCallback_t *c) {
  if (c->m_info.m_eState == k_ESteamNetworkingConnectionState_Connecting) {
    if (net()->AcceptConnection(c->m_hConn) == k_EResultOK)
      net()->SetConnectionPollGroup(c->m_hConn, server.group);
  } else if (c->m_info.m_eState == k_ESteamNetworkingConnectionState_ClosedByPeer ||
             c->m_info.m_eState == k_ESteamNetworkingConnectionState_ProblemDetectedLocally) {
    net()->CloseConnection(c->m_hConn, 0, nullptr, false);
  }
}
void client_changed(SteamNetConnectionStatusChangedCallback_t *c) {
  if (c->m_info.m_eState == k_ESteamNetworkingConnectionState_Connected) {
    client.up = true;
    lanes(c->m_hConn);
    auto first = client.first.find(c->m_hConn);
    if (first != client.first.end())
      send(c->m_hConn, first->second, k_nSteamNetworkingSend_ReliableNoNagle);
  } else if (c->m_info.m_eState == k_ESteamNetworkingConnectionState_ClosedByPeer ||
             c->m_info.m_eState == k_ESteamNetworkingConnectionState_ProblemDetectedLocally) {
    fprintf(stderr, "a connection ended: %s\n", c->m_info.m_szEndDebug);
    client.ended = true;
    net()->CloseConnection(c->m_hConn, 0, nullptr, false);
  }
}

void serve(const SteamNetworkingIPAddr &at, const std::filesystem::path &dir) {
  server.group = net()->CreatePollGroup();
  if (net()->CreateListenSocketIP(at, 0, nullptr) == k_HSteamListenSocket_Invalid) fail("listen");
  std::ofstream(dir / "ready");
  std::ostringstream log;
  uint64_t slot = 0, bytes = 0;
  auto end_slot = [&] {
    if (bytes) log << "f " << slot << ' ' << bytes << '\n';
    bytes = 0;
  };
  auto look = Clock::now();
  for (;;) {
    net()->RunCallbacks();
    SteamNetworkingMessage_t *in[256];
    int n = net()->ReceiveMessagesOnPollGroup(server.group, in, 256);
    uint64_t now = now_ns();
    for (int i = 0; i < n; i++) {
      auto *p = static_cast<const uint8_t *>(in[i]->m_pData);
      if (p[0] == File) {
        if (now / 100000000 != slot) {
          end_slot();
          slot = now / 100000000;
        }
        bytes += in[i]->m_cbSize;
      } else {
        uint64_t due = number_at(p + 5, 8);
        log << "m " << int(p[0]) << ' ' << number_at(p + 1, 4) << ' '
            << (now > due ? (now - due) / 1000 : 0) << '\n';
      }
      in[i]->Release();
    }
    if (n == 0) std::this_thread::sleep_for(NAP);
    if (Clock::now() - look > milliseconds(50)) {
      look = Clock::now();
      if (std::filesystem::exists(dir / "done")) break;
    }
  }
  end_slot();
  log << "cpu " << cpu().first << '\n';
  std::ofstream(dir / "server") << log.str();
}

void run(const SteamNetworkingIPAddr &to, const std::string &program, bool reliable,
         seconds length, const std::filesystem::path &dir) {
  for (int i = 0; !std::filesystem::exists(dir / "ready"); i++) {
    if (i == 500) fail("no server");
    std::this_thread::sleep_for(milliseconds(10));
  }
  const bool setup = program == "setup", file = program == "both" || program == "bulk",
             timed = program == "game" || program == "both";
  HSteamNetConnection conn = k_HSteamNetConnection_Invalid;
  if (!setup) {
    conn = net()->ConnectByIPAddress(to, 0, nullptr);
    while (!client.up) {
      if (client.ended) fail("not connected");
      net()->RunCallbacks();
      std::this_thread::sleep_for(NAP);
    }
  }
  const auto start = Clock::now();
  const uint64_t start_clock = now_ns(), machine = cpu().second;
  const auto end = start + length, over = end + (program == "bulk" ? milliseconds(500) : seconds(5));
  uint32_t sent[3] = {}, connections = 0;
  std::vector<int64_t> late;
  const Bytes part(CHUNK, File);
  for (auto now = start; now < over; now = Clock::now()) {
    net()->RunCallbacks();
    if (!setup && client.ended) fail("the connection ended");
    for (int i = 0; timed && i < 3; i++) {
      for (;; sent[i]++) {
        auto at = SHAPES[i].every * sent[i];
        if (start + at > now || at >= length) break;
        late.push_back(duration_cast<microseconds>(now - start - at).count());
        int flags = SHAPES[i].kind == Event || reliable
                        ? k_nSteamNetworkingSend_ReliableNoNagle
                        : k_nSteamNetworkingSend_UnreliableNoNagle;
        send(conn, message(SHAPES[i].kind, SHAPES[i].size, sent[i], start_clock + at.count()),
             flags);
      }
    }
    if (setup && now < end && now >= start + milliseconds(100) * connections) {
      Bytes m = message(Event, 40, connections++, now_ns());
      client.first[net()->ConnectByIPAddress(to, 0, nullptr)] = m;
    }
    if (file && now < end) {
      // The small messages need room in the same buffer, so the file takes half of it.
      SteamNetConnectionRealTimeStatus_t s;
      if (net()->GetConnectionRealTimeStatus(conn, &s, 0, nullptr) != k_EResultOK) fail("status");
      for (int held = s.m_cbPendingReliable + s.m_cbSentUnackedReliable; held < BUFFER / 2;
           held += CHUNK)
        if (send(conn, part, k_nSteamNetworkingSend_Reliable) != k_EResultOK) break;
    }
    std::this_thread::sleep_for(NAP);
  }
  auto [own, busy] = cpu();
  std::sort(late.begin(), late.end());
  auto at = [&](size_t p) { return late.empty() ? 0 : late[(late.size() - 1) * p / 100]; };
  int64_t drift = int64_t(now_ns() - start_clock) -
                  duration_cast<nanoseconds>(Clock::now() - start).count();
  std::ofstream(dir / "client") << "start " << start_clock << "\nlate " << at(99) << ' ' << at(100)
                                << "\ncpu " << own << "\nmachine " << busy - machine << "\ndrift "
                                << drift / 1000 << '\n';
}

int main(int argc, char **argv) {
  if (argc != 6) fail("server|client TRANSPORT PROGRAM SECONDS DIRECTORY");
  const std::string end = argv[1], transport = argv[2], program = argv[3];
  const std::filesystem::path dir = argv[5];
  SteamNetworkingErrMsg error;
  if (!GameNetworkingSockets_Init(nullptr, error)) fail(error);
  auto *utils = SteamNetworkingUtils();
  auto set = [&](ESteamNetworkingConfigValue what, int value) {
    if (!utils->SetGlobalConfigValueInt32(what, value)) fail("a setting was refused");
  };
  set(k_ESteamNetworkingConfig_SendBufferSize, BUFFER);
  set(k_ESteamNetworkingConfig_RecvBufferSize, BUFFER);
  set(k_ESteamNetworkingConfig_RecvBufferMessages, 100000);
  if (transport == "gns-told") {
    const char *rate = getenv("LINES_RATE");
    if (!rate || atoi(rate) <= 0) fail("LINES_RATE is missing");
    // It has no congestion control: both limits are the rate.
    set(k_ESteamNetworkingConfig_SendRateMin, atoi(rate));
    set(k_ESteamNetworkingConfig_SendRateMax, atoi(rate));
  }
  utils->SetGlobalCallback_SteamNetConnectionStatusChanged(end == "server" ? server_changed
                                                                          : client_changed);
  const char *address = getenv("LINES_SERVER");
  SteamNetworkingIPAddr at;
  if (!at.ParseString(address ? address : "10.9.3.2:7000")) fail("address");
  if (end == "server")
    serve(at, dir);
  else
    run(at, program, transport == "gns-reliable", seconds(atoi(argv[4])), dir);
  // The logs are written. Its own shutdown would linger for the connections.
  fflush(nullptr);
  _exit(0);
}
