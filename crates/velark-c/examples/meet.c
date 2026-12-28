/* Two clients meet directly, or find that they cannot. Start a server that both reach, then two
 * clients anywhere with the key that it prints:
 *
 *     ./meet server 0.0.0.0:7000
 *     ./meet client <address of the server>:7000 <key>
 *
 * Anybody with the key gets in, so stop the server after the test. */
#include "velark_kit.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define WAIT_MS 10000
#define ASK "are you there?"

static int32_t check(int32_t result) {
    if (result < 0) {
        fprintf(stderr, "%s\n", velark_error_text(result));
        exit(1);
    }
    return result;
}
static int fail(const char *why) {
    fprintf(stderr, "%s\n", why);
    exit(1);
}
static void say(const char *line) {
    puts(line);
    fflush(stdout);
}
/* The next event, which has to come in time. */
static void next(velark_node *node, uint32_t wait_ms, velark_kit_event *event) {
    if (!check(velark_node_next(node, wait_ms, event)))
        fail("nothing happens");
}
static void answer(velark_node *node, const velark_kit_event *call) {
    check(velark_node_answer(node, call->request, call->data, call->len));
}

/* Introduces every two that come one after the other, and answers calls. */
static int serve(const char *local) {
    uint8_t secret[VELARK_KEY_BYTES], key[VELARK_KEY_BYTES];
    velark_node_config *config;
    velark_node *node;
    velark_kit_event event;
    uint64_t waiting = 0;
    char address[64];
    int32_t result;
    int i, somebody = 0;

    check(velark_key_generate(secret, key));
    config = velark_node_config_new(secret);
    check(velark_node_config_set(config, VELARK_NODE_STRANGERS, 16));
    check(velark_node_listen(config, local, &node));
    velark_node_config_free(config);
    check(velark_node_local_address(node, address, sizeof address));
    printf("at %s\nkey ", address);
    for (i = 0; i < VELARK_KEY_BYTES; i++)
        printf("%02x", key[i]);
    say("");
    for (;;) {
        if (!check(velark_node_next(node, 1000, &event)))
            continue;
        switch (event.kind) {
        case VELARK_KIT_CONNECTED:
            if (somebody) {
                result = velark_node_introduce(node, waiting, event.peer);
                if (result >= 0) {
                    somebody = 0;
                    break;
                }
                /* Such as when the first one has just left. Then this one waits. */
                say(velark_error_text(result));
            }
            waiting = event.peer;
            somebody = 1;
            break;
        case VELARK_KIT_DISCONNECTED:
            if (event.peer == waiting)
                somebody = 0;
            break;
        case VELARK_KIT_CALL:
            answer(node, &event);
            break;
        case VELARK_KIT_ENDED:
            check(event.error);
            return 1;
        default:
            break;
        }
    }
}

/* Ask once and wait for the answer. */
static void ask(velark_node *node) {
    velark_kit_event event;
    uint32_t request;

    check(velark_node_call(node, 0, 1, ASK, sizeof ASK - 1, WAIT_MS, &request));
    do {
        next(node, 2 * WAIT_MS, &event);
        if (event.kind == VELARK_KIT_CALL_FAILED || event.kind == VELARK_KIT_ENDED)
            fail("no answer");
    } while (event.kind != VELARK_KIT_ANSWER);
    if (event.len != sizeof ASK - 1 || memcmp(event.data, ASK, event.len) != 0)
        fail("a wrong answer");
}

/* The guest calls ten times and leaves, the host answers. */
static void talk(velark_node *direct, int hosts) {
    velark_kit_event event;
    int count = 0;

    if (!hosts) {
        for (; count < 10; count++)
            ask(direct);
        return;
    }
    for (;;) {
        next(direct, WAIT_MS, &event);
        if (event.kind == VELARK_KIT_CALL) {
            answer(direct, &event);
            count++;
        } else if (event.kind == VELARK_KIT_DISCONNECTED || event.kind == VELARK_KIT_ENDED) {
            if (count < 10)
                fail("it left too early");
            return;
        }
    }
}

static int go(const char *remote, const char *text) {
    uint8_t secret[VELARK_KEY_BYTES], ours[VELARK_KEY_BYTES], key[VELARK_KEY_BYTES];
    velark_node_config *config;
    velark_node *node, *direct;
    velark_kit_event event;
    int i, hosts;

    if (strlen(text) != 2 * VELARK_KEY_BYTES ||
        strspn(text, "0123456789abcdefABCDEF") != 2 * VELARK_KEY_BYTES)
        fail("bad key");
    for (i = 0; i < VELARK_KEY_BYTES; i++) {
        char digits[3] = {0};
        memcpy(digits, text + 2 * i, 2);
        key[i] = (uint8_t)strtoul(digits, NULL, 16);
    }
    check(velark_key_generate(secret, ours));
    config = velark_node_config_new(secret);
    check(velark_node_connect(config, remote, key, &node));
    velark_node_config_free(config);
    next(node, 2 * WAIT_MS, &event);
    if (event.kind != VELARK_KIT_CONNECTED)
        fail("the server does not answer");
    say("connected to the server, waiting for another client");
    do {
        while (!check(velark_node_next(node, 1000, &event)))
            ;
        if (event.kind == VELARK_KIT_ENDED)
            fail("the server has gone");
    } while (event.kind != VELARK_KIT_INTRODUCED);
    hosts = event.value == 1;
    check(velark_node_meet(node, event.request, NULL, &direct));
    next(direct, 4 * WAIT_MS, &event);
    if (event.kind == VELARK_KIT_CONNECTED) {
        say("found a way");
        /* From here on nothing can go through the server. */
        velark_node_free(node);
        talk(direct, hosts);
        velark_node_free(direct);
        say("DIRECT");
    } else {
        printf("no direct way: %s\n", velark_error_text(event.error));
        velark_node_free(direct);
        ask(node);
        velark_node_free(node);
        say("SERVER");
    }
    return 0;
}

int main(int count, char **words) {
    if (count == 3 && strcmp(words[1], "server") == 0)
        return serve(words[2]);
    if (count == 4 && strcmp(words[1], "client") == 0)
        return go(words[2], words[3]);
    return fail("meet server <ip:port> | meet client <ip:port> <key>");
}
