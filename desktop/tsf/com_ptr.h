/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#pragma once

#include <unknwn.h>

template <typename T>
class ComPtr {
 public:
  ComPtr() : ptr_(nullptr) {}
  ComPtr(T* p) : ptr_(p) {
    if (ptr_) ptr_->AddRef();
  }
  ComPtr(const ComPtr& other) : ptr_(other.ptr_) {
    if (ptr_) ptr_->AddRef();
  }
  ComPtr(ComPtr&& other) noexcept : ptr_(other.ptr_) {
    other.ptr_ = nullptr;
  }
  ~ComPtr() { Release(); }

  ComPtr& operator=(T* p) {
    if (ptr_ != p) {
      if (p) p->AddRef();
      Release();
      ptr_ = p;
    }
    return *this;
  }

  ComPtr& operator=(const ComPtr& other) { return operator=(other.ptr_); }

  ComPtr& operator=(ComPtr&& other) noexcept {
    if (this != &other) {
      Release();
      ptr_ = other.ptr_;
      other.ptr_ = nullptr;
    }
    return *this;
  }

  void Attach(T* p) {
    Release();
    ptr_ = p;
  }

  T* Detach() {
    T* p = ptr_;
    ptr_ = nullptr;
    return p;
  }

  void Release() {
    if (ptr_) {
      ptr_->Release();
      ptr_ = nullptr;
    }
  }

  T* Get() const { return ptr_; }
  T** Put() {
    Release();
    return &ptr_;
  }
  T* operator->() const { return ptr_; }
  operator T*() const { return ptr_; }
  explicit operator bool() const { return ptr_ != nullptr; }

 private:
  T* ptr_;
};
