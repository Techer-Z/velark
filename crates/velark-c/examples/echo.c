/* A server and a client in one program that never waits, like a game that hosts and plays.
 * The client sends its position in every frame and one line of chat, and the server sends
 * everything back. See README.md for how to build it. */
#include "velark.h"

#include <stdio.h>
#include <string.h>

enum { POSITION = 1, CHAT = 2 };

/* Stop at the first thing that goes wrong. */
#define TRY(call)                                                              \
    do {                                                                       \
        int32_t code_ = (call);                                                \
        if (code_ < 0) {                                                       \
            fprintf(stderr, "%s: %s\n", #call, velark_error_text(code_));      \
            return 1;                                                          \
        }                                                                      \
    } while (0)

static velark_config *settings(const uint8_t secret[VELARK_KEY_BYTES]) {
    velark_config *config = velark_config_new(secret);
    if (velark_config_channel(config, POSITION, VELARK_LATEST) < 0 ||
        velark_config_channel_set(config, POSITION, VELARK_CHANNEL_PRIORITY, 0) < 0 ||
        velark_config_channel(config, CHAT, VELARK_RELIABLE) < 0) {
        velark_config_free(config);
        return NULL;
    }
    return config;
}

int main(void) {
    uint8_t server_secret[VELARK_KEY_BYTES], server_key[VELARK_KEY_BYTES];
    uint8_t client_secret[VELARK_KEY_BYTES], client_key[VELARK_KEY_BYTES];
    velark_config *config;
    velark_socket *server = NULL, *client = NULL;
    velark_event event;
    uint32_t session, positions = 0, frame;
    int connected = 0, talked = 0, closed = 0;
    char address[64];
    uint64_t rtt = 0;

    if (velark_abi() != VELARK_ABI) {
        fprintf(stderr, "this library does not fit the header\n");
        return 1;
    }
    /* Real programs keep their secret key and are told the public one of the other end. */
    TRY(velark_key_generate(server_secret, server_key));
    TRY(velark_key_generate(client_secret, client_key));

    config = settings(server_secret);
    TRY(velark_config_allow(config, client_key));
    TRY(velark_listen(config, "127.0.0.1:0", &server));
    velark_config_free(config);
    TRY(velark_local_address(server, address, sizeof address));

    config = settings(client_secret);
    TRY(velark_connect(config, "127.0.0.1:0", address, server_key, &client, &session));
    velark_config_free(config);

    for (frame = 0; frame < 5000 && !closed; frame++) {
        int32_t got;
        while ((got = velark_poll(server, 0, &event)) > 0)
            if (event.kind == VELARK_EVENT_MESSAGE)
                TRY(velark_send(server, event.session, event.channel, event.data, event.len));
        TRY(got);

        /* In place of drawing: wait a millisecond for something to come. */
        while ((got = velark_poll(client, 1, &event)) > 0) {
            if (event.kind == VELARK_EVENT_CONNECTED) {
                connected = 1;
                TRY(velark_send(client, session, CHAT, "hello", 5));
            } else if (event.kind == VELARK_EVENT_CLOSED) {
                closed = 1;
            } else if (event.channel == POSITION) {
                positions++;
            } else {
                printf("chat: %.*s\n", (int)event.len, (const char *)event.data);
                talked = event.len == 5 && memcmp(event.data, "hello", 5) == 0;
            }
        }
        TRY(got);
        if (connected && !closed) {
            float position[2];
            position[0] = (float)frame;
            position[1] = 1.0f;
            TRY(velark_send(client, session, POSITION, position, sizeof position));
        }
        if (positions >= 100 && talked && !closed) {
            uint64_t tracked, resent, sent;
            TRY(velark_stat(client, session, VELARK_STAT_RTT_US, &rtt));
            TRY(velark_stat(client, session, VELARK_STAT_PACKETS_TRACKED, &tracked));
            TRY(velark_stat(client, session, VELARK_STAT_PACKETS_RESENT, &resent));
            TRY(velark_stat(client, session, VELARK_STAT_PACKETS_SENT, &sent));
            if (!tracked || tracked > sent || resent > tracked) return 1;
            TRY(velark_close(client, session, 0));
        }
    }
    velark_free(client);
    velark_free(server);
    printf("%u positions came back, round trip %u us\n", positions, (unsigned)rtt);
    return positions >= 100 && talked && closed ? 0 : 1;
}
