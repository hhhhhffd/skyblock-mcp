package main

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestParseRequest(t *testing.T) {
	valid := `{"member":{"currencies":{"coin_purse":10}},"museum":null,"bank":5,"force":true}`
	in, err := parseRequest(strings.NewReader(valid))
	if err != nil {
		t.Fatalf("valid request rejected: %v", err)
	}
	if in.museum != nil || in.bank != 5 || !in.force || in.member.Currencies.CoinPurse != 10 {
		t.Fatalf("unexpected parsed input: %+v", in)
	}

	withMuseum := `{"member":{},"museum":{"value":42}}`
	in, err = parseRequest(strings.NewReader(withMuseum))
	if err != nil || in.museum == nil || in.museum.Value != 42 {
		t.Fatalf("museum not parsed: %+v, %v", in.museum, err)
	}

	rejected := map[string]string{
		"not JSON":          `{"member":`,
		"missing member":    `{"bank":1}`,
		"null member":       `{"member":null}`,
		"negative bank":     `{"member":{},"bank":-1}`,
		"member not object": `{"member":[1,2]}`,
		"museum not object": `{"member":{},"museum":"x"}`,
	}
	for name, body := range rejected {
		if _, err := parseRequest(strings.NewReader(body)); err == nil {
			t.Errorf("%s: expected an error", name)
		}
	}
}

func TestHandlerRejectsInvalidBodyBeforeFetching(t *testing.T) {
	recorder := httptest.NewRecorder()
	request := httptest.NewRequest(http.MethodPost, "/networth", strings.NewReader(`{"bank":1}`))
	networthHandler(recorder, request)
	if recorder.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, want %d", recorder.Code, http.StatusBadRequest)
	}
}
